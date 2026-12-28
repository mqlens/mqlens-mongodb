import React, { useState, useEffect, useId, useRef, useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { AIChatPanel, type ChatMessage } from './AIChatPanel';
import { QueryEditor } from './QueryEditor';
import { FindQueryBar } from './FindQueryBar';
import { useCollectionSchema } from '../lib/useCollectionSchema';
import { collectionRef, type GeneratedQuery } from '../lib/mongoCommand';
import { collationSummary, type Collation } from '@/lib/collation';
import { CollationControl } from './CollationControl';
import { docToShell, parseShellJson, parseQueryObject, shellDocErrorKey, shellDocErrorParams, type ShellDocNotices } from '../lib/shellDoc';
import { openUrl } from '@tauri-apps/plugin-opener';
import { addFilterCondition, addProjectionField, sortByField } from '../lib/queryFromCell';
import { getBehaviorSettings, useBehaviorSettings } from '../lib/behaviorSettings';
import { bareObjectIdFilter, resolveFindFilter } from '../lib/objectIdQuery';
import {
  loadCollectionQueries,
  saveQuery,
  deleteSavedQuery,
  setDefaultQuery,
  QUERIES_CHANGED_EVENT,
  type SavedQuery,
  type HistoryEntry,
} from '../lib/queryStore';
import {
  loadFavoriteItems,
  toggleFavoriteItem,
  isItemFavorited,
  FAVORITES_CHANGED_EVENT,
  type FavoriteItem,
} from '../lib/favoriteItems';
import { useDialogs } from './dialogs/DialogProvider';
import { Button } from '@/components/ui/button';
import { Badge } from '@/components/ui/badge';
import { Combobox } from '@/components/ui/combobox';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { ScrollArea } from '@/components/ui/scroll-area';
import {
  ResizablePanelGroup,
  ResizablePanel,
  ResizableHandle,
} from '@/components/ui/resizable';
import { useDefaultLayout, type Layout } from 'react-resizable-panels';
import { restorableLayout } from '@/lib/restorableLayout';
import { cn } from '@/lib/utils';
import { formatShortcut, shortcutById } from '@/lib/shortcuts';
import {
  Play, 
  AlertCircle,
  Cpu,
  User,
  Server,
  Database,
  ChevronRight,
  ChevronUp,
  FolderOpen,
  Layers,
  Save, 
  History, 
  Anchor, 
  ExternalLink, 
  Sparkles, 
  DatabaseZap,
  Trash2,
  CalendarDays,
  Check,
  ChevronDown,
  Plus,
  Download,
  Upload,
  X,
  Eye,
  EyeOff,
  GripVertical,
  HelpCircle,
  ScanEye,
  RefreshCw,
  Undo2,
  Redo2,
  Heart,
} from 'lucide-react';

interface VisualRule {
  id: string;
  field: string;
  operator: string;
  value: string;
  /** The value is a date: `value` is then a datetime-local input's text, in UTC. */
  kind?: 'date';
}

// The operators a single date value works with. $in and $nin take a list,
// $regex a pattern and $exists a boolean.
const DATE_OPERATORS = new Set(['$eq', '$ne', '$gt', '$gte', '$lt', '$lte']);

// An EJSON date (`{ $date: … }`, which is also what parseShellJson makes of
// ISODate()) as a datetime-local input's text in UTC, to the millisecond.
// Null when the value is not a date, or is one the input cannot show: a
// year outside 0001-9999 has a six-digit ISO form.
const ejsonDateToInput = (v: any): string | null => {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const keys = Object.keys(v);
  if (keys.length !== 1 || keys[0] !== '$date') return null;
  const raw = v.$date;
  const d = new Date(raw && typeof raw === 'object' && '$numberLong' in raw ? Number(raw.$numberLong) : raw);
  const year = d.getUTCFullYear();
  return Number.isNaN(d.getTime()) || year < 1 || year > 9999 ? null : d.toISOString().slice(0, 23);
};

// A datetime-local input's text (to the minute, second or millisecond) as an
// EJSON date, read as UTC. An empty input is an empty value, as for text.
const inputToEjsonDate = (value: string): any => {
  if (!value) return '';
  const d = new Date(`${value}Z`);
  return { $date: Number.isNaN(d.getTime()) ? value : d.toISOString() };
};

interface ProjectionRule {
  id: string;
  field: string;
  include: boolean;
}

interface SortRule {
  id: string;
  field: string;
  direction: 1 | -1;
}

export interface PipelineStage {
  id: string;
  operator: string;
  content: string;
  disabled?: boolean;
  collapsed?: boolean;
}

export interface BuilderState {
  queryMode: 'find' | 'aggregate';
  filterQuery: string;
  sortQuery: string;
  projectionQuery: string;
  limit: string;
  skip: string;
  stages: PipelineStage[];
  collation?: Collation;
  /** Query-bar Options disclosure. Undefined until the user toggles it, so a
   *  fresh tab still auto-reveals when a query arrives with options set. */
  optionsOpen?: boolean;
}

export const DEFAULT_BUILDER_STATE: BuilderState = {
  queryMode: 'find',
  // The query/sort/projection fields start empty (not "{}") — an empty field
  // means "no filter", which handleRun treats as {}. Keeps the bar uncluttered.
  filterQuery: '',
  sortQuery: '',
  projectionQuery: '',
  limit: '50',
  skip: '0',
  stages: [{ id: 'stage-1', operator: '$match', content: '{\n  \n}' }],
};

// Unique per stage, so state keyed by stage id (previews) never lands on a
// stage from another pipeline that a load, undo or redo swapped in.
const newStageId = () => `stage-${Math.random().toString(36).substr(2, 9)}`;

const stagesFromPipeline = (pipeline: unknown[]): PipelineStage[] =>
  pipeline.map((stage) => {
    const obj = (stage && typeof stage === 'object' ? stage : {}) as Record<string, unknown>;
    const operator = Object.keys(obj)[0] ?? '$match';
    return {
      id: newStageId(),
      operator,
      content: JSON.stringify(obj[operator] ?? {}, null, 2),
    };
  });

/** Derive editor state from a tab's last executed find or aggregate query. */
export function builderStateFromQueryTab(
  lastQuery?: { filter: string; sort: string; projection: string; limit: number; skip: number },
  lastAggregate?: Record<string, unknown>[],
  collation?: Collation,
): BuilderState {
  if (lastAggregate && lastAggregate.length > 0) {
    return {
      ...DEFAULT_BUILDER_STATE,
      limit: String(getBehaviorSettings().pageSize),
      queryMode: 'aggregate',
      stages: stagesFromPipeline(lastAggregate),
      collation,
    };
  }
  if (lastQuery) {
    // A stored "{}" is the canonical empty query; show it as a blank field.
    const blankIfEmpty = (s: string) => (s.trim() === '{}' ? '' : s);
    return {
      ...DEFAULT_BUILDER_STATE,
      queryMode: 'find',
      filterQuery: blankIfEmpty(lastQuery.filter),
      sortQuery: blankIfEmpty(lastQuery.sort),
      projectionQuery: blankIfEmpty(lastQuery.projection),
      limit: String(lastQuery.limit),
      skip: String(lastQuery.skip),
      collation,
    };
  }
  return { ...DEFAULT_BUILDER_STATE, limit: String(getBehaviorSettings().pageSize) };
}

// Serialize the current builder state into a GeneratedQuery — the same value
// handleRun executes — so Save/Default capture exactly what would run.
// Invalid JSON degrades to {} (find) or a dropped stage (aggregate).
export function builderStateToQuery(state: BuilderState): GeneratedQuery {
  const collation = state.collation && { collation: state.collation };
  const parse = (s: string): unknown => {
    try {
      return s.trim() ? parseShellJson(s) : {};
    } catch {
      return {};
    }
  };
  if (state.queryMode === 'aggregate') {
    const pipeline = state.stages
      .filter((stage) => !stage.disabled && stage.content.trim())
      .map((stage) => ({ [stage.operator]: parseShellJson(stage.content) }));
    return { queryType: 'aggregate', pipeline, ...collation };
  }
  return {
    queryType: 'find',
    filter: parse(state.filterQuery),
    sort: parse(state.sortQuery),
    projection: parse(state.projectionQuery),
    limit: Number(state.limit) || getBehaviorSettings().pageSize,
    skip: Number(state.skip) || 0,
    ...collation,
  };
}

interface DocumentViewerProps {
  connectionId?: string;
  connectionName: string;
  /**
   * Namespace for this connection's saved queries, default query and history.
   *
   * Separate from `connectionName` because that is a label — editable, and not
   * unique — while this is an identity. They are the same string for an
   * ordinary saved connection; they differ for one the user never saved, so a
   * trial session cannot read or write a saved profile's queries (#369 review).
   */
  queryStoreKey?: string;
  /**
   * True when this connection was never saved, so nothing keyed on it can
   * outlive the session.
   *
   * Passed rather than derived from `queryStoreKey`: that key is the display
   * name for an ordinary connection, and a display name beginning "ephemeral:"
   * would otherwise lock a perfectly saved connection out of its own favourites
   * (#369 review).
   */
  ephemeral?: boolean;
  /** Auth username parsed from the connection URI; empty when the connection has no credentials. */
  connectionUser?: string;
  databaseName: string;
  collectionName: string;
  onExecute: (query: { filter: string; sort: string; projection: string; limit: number; skip: number; collation?: Collation }) => void;
  onExecuteAggregate?: (pipeline: Record<string, unknown>[], collation?: Collation) => void;
  /** Runs a pipeline for a stage preview and returns its rows, leaving the
   *  results grid alone. Omit to hide the per-stage preview. */
  onPreviewAggregate?: (pipeline: Record<string, unknown>[], collation?: Collation) => Promise<Record<string, any>[]>;
  onExplain: (filter: string, collation?: Collation) => Promise<string>;
  // Explain a full aggregation pipeline (M1). Receives the pipeline as a JSON string.
  onExplainAggregate?: (pipeline: string, collation?: Collation) => Promise<string>;
  onOpenShell?: (command: string) => void;
  onOpenExport?: () => void;
  onImport?: () => void;
  /** Explain cannot run on this connection (a server connection); the explain controls do nothing. */
  explainBlocked?: boolean;
  /** Aggregation cannot run on this connection (a server connection); its mode is not offered. */
  aggregateBlocked?: boolean;
  /** This connection cannot apply a collation (a server connection). */
  collationBlocked?: boolean;
  loading: boolean;
  availableFields?: string[];
  /** Restored when remounting this tab's viewer (see App tab cache). */
  initialBuilderState?: BuilderState;
  onBuilderStateChange?: (state: BuilderState) => void;
  /** What the results pager last asked for, with a revision only it bumps.
   *
   *  The values travel WITH the revision on purpose. Syncing from the executed
   *  `lastQuery` instead was wrong twice over: keyed on the values it fired on
   *  mount (discarding a restored but unexecuted edit) and when an unrelated
   *  in-flight run landed (discarding input typed after Run); keyed on the
   *  revision it fired one render too early, because App bumps the revision
   *  before the query resolves — so the builder synced to the OLD page size and
   *  never corrected. One atomic object removes the window entirely. */
  pagerRequest?: { limit: number; skip: number; revision: number };
  /** Identifies this tab's chat so an in-flight AI request survives the
   *  unmount that happens when the user switches tabs. */
  chatSessionKey?: string;
  /** Which stored conversation this tab has open, and the way back to App so
   *  the choice survives a tab switch. */
  aiChatId?: string;
  onAIChatIdChange?: (chatId: string) => void;
  /** Restored when remounting this tab's AI helper (see App tabChatCache). */
  initialChatMessages?: ChatMessage[];
  onChatMessagesChange?: (messages: ChatMessage[]) => void;
  /** Whether the AI helper panel was open when this tab was last shown. */
  /** The TAB's remembered open state, or undefined when the tab has none yet —
   *  a real `false` and "no answer" mean different things here, see the mount
   *  default below. */
  initialAIHelperOpen?: boolean;
  onAIHelperOpenChange?: (isOpen: boolean) => void;
  children?: React.ReactNode;
}

// Comparison operators are bare symbols (=, !=, >, ...), not language, so they
// stay literal `label`s. The word operators (in / not in / regex / exists)
// are real English words a German user reads as prose, so they route through
// `labelKey` instead — same module-level-constant pattern as STAGE_OPERATORS
// below, translated at render time.
const OPERATORS: { value: string; label?: string; labelKey?: string }[] = [
  { value: '$eq', label: '=' },
  { value: '$ne', label: '!=' },
  { value: '$gt', label: '>' },
  { value: '$gte', label: '>=' },
  { value: '$lt', label: '<' },
  { value: '$lte', label: '<=' },
  { value: '$in', labelKey: 'documentViewer.builder.operators.in' },
  { value: '$nin', labelKey: 'documentViewer.builder.operators.notIn' },
  { value: '$regex', labelKey: 'documentViewer.builder.operators.regex' },
  { value: '$exists', labelKey: 'documentViewer.builder.operators.exists' },
];

// MongoDB aggregation pipeline stages, grouped for the stage-operator picker.
// `group` stays a stable English identifier; the visible group heading is
// looked up from `labelKey` at render time, since this constant is
// module-level and can't call the useTranslation hook. Each stage's one-line
// description is `documentViewer.pipeline.stageDescriptions.<name without $>`.
const STAGE_OPERATORS: { group: string; labelKey: string; stages: string[] }[] = [
  {
    group: 'Filtering & shaping',
    labelKey: 'documentViewer.pipeline.stageGroups.filtering',
    stages: ['$match', '$project', '$addFields', '$set', '$unset', '$replaceRoot', '$replaceWith', '$redact'],
  },
  {
    group: 'Grouping & aggregation',
    labelKey: 'documentViewer.pipeline.stageGroups.grouping',
    stages: ['$group', '$bucket', '$bucketAuto', '$sortByCount', '$count', '$facet'],
  },
  {
    group: 'Ordering & limiting',
    labelKey: 'documentViewer.pipeline.stageGroups.ordering',
    stages: ['$sort', '$limit', '$skip', '$sample'],
  },
  {
    group: 'Arrays & joins',
    labelKey: 'documentViewer.pipeline.stageGroups.arraysJoins',
    stages: ['$unwind', '$lookup', '$graphLookup', '$unionWith'],
  },
  {
    group: 'Windows & time series',
    labelKey: 'documentViewer.pipeline.stageGroups.windows',
    stages: ['$setWindowFields', '$densify', '$fill'],
  },
  {
    group: 'Geospatial',
    labelKey: 'documentViewer.pipeline.stageGroups.geospatial',
    stages: ['$geoNear'],
  },
  {
    group: 'Sources & output',
    labelKey: 'documentViewer.pipeline.stageGroups.sourcesOutput',
    stages: ['$documents', '$out', '$merge'],
  },
];

// How many documents a stage preview shows on each side.
const PREVIEW_LIMIT = 20;
// Stages that write: previewing one would run the write.
const WRITE_STAGES = new Set(['$out', '$merge']);

interface StagePreview {
  loading: boolean;
  input?: Record<string, any>[];
  output?: Record<string, any>[];
  // An earlier enabled $sample: each side ran it apart, so they hold different samples.
  sampled?: boolean;
  error?: string;
}

// A stage's preview: what goes in (the previous stages' output, or the
// collection for the first stage) beside what comes out.
const StagePreviewPanel = ({ index, preview, onRefresh }: { index: number; preview: StagePreview; onRefresh: () => void }) => {
  const { t: td } = useTranslation('documents');
  const side = (key: 'input' | 'output', docs: Record<string, any>[] | undefined) => (
    <div className="flex min-w-0 flex-col" data-testid={`stage-preview-${key}-${index}`}>
      <div className="px-2 py-1 text-[9px] font-bold uppercase tracking-wide text-muted-foreground">
        {td(`documentViewer.pipeline.preview.${key}`)}
        {docs && <span className="ml-1 font-normal normal-case">{td('documentViewer.pipeline.preview.docCount', { count: docs.length })}</span>}
      </div>
      <div className="max-h-56 min-h-0 overflow-auto px-2 pb-2">
        {docs?.length === 0 && <div className="text-[11px] italic text-muted-foreground">{td('documentViewer.pipeline.preview.empty')}</div>}
        {docs?.map((doc, i) => (
          <pre key={i} className="select-text whitespace-pre-wrap break-all border-b border-border/50 py-1 font-mono text-[11px] text-foreground last:border-0">
            {docToShell(doc)}
          </pre>
        ))}
      </div>
    </div>
  );
  return (
    <div className="border-t border-border bg-muted/20" data-testid={`stage-preview-${index}`}>
      <div className="flex items-center gap-1 px-2 pt-1 text-[10px] text-muted-foreground">
        <span>{td('documentViewer.pipeline.preview.caption', { count: PREVIEW_LIMIT })}</span>
        <div className="flex-grow" />
        <Button variant="ghost" size="icon" className="h-5 w-5" onClick={onRefresh} disabled={preview.loading} title={td('documentViewer.pipeline.preview.refresh')} aria-label={td('documentViewer.pipeline.preview.refresh')}>
          <RefreshCw size={10} className={cn(preview.loading && 'animate-spin')} />
        </Button>
      </div>
      {preview.sampled && !preview.error && (
        <div className="px-2 pt-1 text-[10px] text-amber-600 dark:text-amber-400" role="note">{td('documentViewer.pipeline.preview.sampled')}</div>
      )}
      {preview.error ? (
        <div className="px-2 pb-2 font-mono text-[11px] text-destructive" role="alert">{preview.error}</div>
      ) : (
        <div className={cn('grid grid-cols-2 divide-x divide-border', preview.loading && 'opacity-60')}>
          {side('input', preview.input)}
          {side('output', preview.output)}
        </div>
      )}
    </div>
  );
};

const stageDocsUrl = (operator: string) =>
  `https://www.mongodb.com/docs/manual/reference/operator/aggregation/${operator.replace(/^\$/, '')}/`;

// Runnable starter body per stage operator, inserted when the user switches
// the operator on a stage whose body they haven't edited yet.
const STAGE_BODY_TEMPLATES: Record<string, string> = {
  '$match': '{\n  \n}',
  '$project': '{\n  \n}',
  '$addFields': '{\n  \n}',
  '$set': '{\n  \n}',
  '$unset': '"field"',
  '$replaceRoot': '{\n  "newRoot": "$field"\n}',
  '$replaceWith': '"$field"',
  '$redact': '{\n  \n}',
  '$group': '{\n  "_id": null\n}',
  '$bucket': '{\n  "groupBy": "$field",\n  "boundaries": [0, 10],\n  "default": "other"\n}',
  '$bucketAuto': '{\n  "groupBy": "$field",\n  "buckets": 5\n}',
  '$sortByCount': '"$field"',
  '$count': '"count"',
  '$facet': '{\n  \n}',
  '$sort': '{\n  \n}',
  '$limit': '10',
  '$skip': '0',
  '$sample': '{\n  "size": 10\n}',
  '$unwind': '"$field"',
  '$lookup': '{\n  "from": "collection",\n  "localField": "field",\n  "foreignField": "field",\n  "as": "joined"\n}',
  '$graphLookup': '{\n  "from": "collection",\n  "startWith": "$field",\n  "connectFromField": "field",\n  "connectToField": "field",\n  "as": "linked"\n}',
  '$unionWith': '"collection"',
  '$setWindowFields': '{\n  "sortBy": {},\n  "output": {}\n}',
  '$densify': '{\n  "field": "field",\n  "range": { "step": 1, "bounds": "full" }\n}',
  '$fill': '{\n  "output": {}\n}',
  '$geoNear': '{\n  "near": { "type": "Point", "coordinates": [0, 0] },\n  "distanceField": "distance"\n}',
  '$documents': '[\n  \n]',
  '$out': '"collection"',
  '$merge': '{\n  "into": "collection"\n}',
};

// A body the user hasn't meaningfully edited: empty, bare braces, or exactly
// one of the templates above (so switching operators keeps replacing it).
const isUntouchedStageBody = (content: string): boolean => {
  const flat = content.replace(/\s/g, '');
  if (flat === '' || flat === '{}') return true;
  return Object.values(STAGE_BODY_TEMPLATES).some((tpl) => tpl.replace(/\s/g, '') === flat);
};

const parseValue = (val: string): any => {
  const trimmed = val.trim();
  if (trimmed === '') return '';
  if (trimmed === 'true') return true;
  if (trimmed === 'false') return false;
  if (trimmed === 'null') return null;
  
  try {
    return JSON.parse(trimmed);
  } catch {
    if (!isNaN(Number(trimmed))) {
      return Number(trimmed);
    }
    return val;
  }
};

const compileRulesToQuery = (rules: VisualRule[], matchType: 'and' | 'or'): string => {
  if (rules.length === 0) return '';
  
  const ruleObjects = rules.map(rule => {
    if (!rule.field || rule.field === '__custom__') return null;
    let parsedValue = rule.kind === 'date' ? inputToEjsonDate(rule.value) : parseValue(rule.value);
    
    const ruleObj: Record<string, any> = {};
    if (rule.operator === '$eq') {
      ruleObj[rule.field] = parsedValue;
    } else if (rule.operator === '$exists') {
      ruleObj[rule.field] = { $exists: rule.value.trim() === 'true' };
    } else {
      ruleObj[rule.field] = { [rule.operator]: parsedValue };
    }
    return ruleObj;
  }).filter(Boolean) as Record<string, any>[];
  
  if (ruleObjects.length === 0) return '';
  
  if (matchType === 'or') {
    return JSON.stringify({ $or: ruleObjects }, null, 2);
  } else {
    const queryObj: Record<string, any> = {};
    ruleObjects.forEach(obj => {
      const [field] = Object.keys(obj);
      const val = obj[field];
      
      if (queryObj[field] !== undefined) {
        if (val && typeof val === 'object' && !Array.isArray(val) &&
            queryObj[field] && typeof queryObj[field] === 'object' && !Array.isArray(queryObj[field])) {
          queryObj[field] = { ...queryObj[field], ...val };
        } else {
          queryObj[field] = val;
        }
      } else {
        queryObj[field] = val;
      }
    });
    return JSON.stringify(queryObj, null, 2);
  }
};

const compileProjectionRules = (rules: ProjectionRule[]): string => {
  if (rules.length === 0) return '';
  const projObj: Record<string, number> = {};
  rules.forEach(r => {
    if (r.field && r.field !== '__custom__') {
      projObj[r.field] = r.include ? 1 : 0;
    }
  });
  return JSON.stringify(projObj, null, 2);
};

const compileSortRules = (rules: SortRule[]): string => {
  if (rules.length === 0) return '';
  const sortObj: Record<string, number> = {};
  rules.forEach(r => {
    if (r.field && r.field !== '__custom__') {
      sortObj[r.field] = r.direction;
    }
  });
  return JSON.stringify(sortObj, null, 2);
};

const parseFieldQuery = (field: string, value: any): VisualRule[] => {
  const rules: VisualRule[] = [];
  // A date compared for equality: `$date` is the value's type, not an operator.
  const equalDate = ejsonDateToInput(value);
  if (equalDate !== null) {
    rules.push({ id: Math.random().toString(36).substr(2, 9), field, operator: '$eq', value: equalDate, kind: 'date' });
    return rules;
  }
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    const keys = Object.keys(value);
    const hasOperators = keys.every(k => k.startsWith('$'));
    
    if (hasOperators && keys.length > 0) {
      keys.forEach(op => {
        const opVal = value[op];
        const date = ejsonDateToInput(opVal);
        rules.push({
          id: Math.random().toString(36).substr(2, 9),
          field,
          operator: op,
          value: date ?? (typeof opVal === 'object' ? JSON.stringify(opVal) : String(opVal)),
          ...(date !== null ? { kind: 'date' as const } : {}),
        });
      });
    } else {
      rules.push({
        id: Math.random().toString(36).substr(2, 9),
        field,
        operator: '$eq',
        value: JSON.stringify(value)
      });
    }
  } else {
    let stringVal = '';
    if (typeof value === 'string') {
      if (value === 'true' || value === 'false' || value === 'null' || !isNaN(Number(value))) {
        stringVal = JSON.stringify(value);
      } else {
        stringVal = value;
      }
    } else {
      stringVal = JSON.stringify(value);
    }
    rules.push({
      id: Math.random().toString(36).substr(2, 9),
      field,
      operator: '$eq',
      value: stringVal
    });
  }
  return rules;
};

const syncRulesFromQuery = (jsonStr: string): { rules: VisualRule[], matchType: 'and' | 'or' } => {
  try {
    const query = parseShellJson(jsonStr);
    if (!query || typeof query !== 'object' || Array.isArray(query)) {
      return { rules: [], matchType: 'and' };
    }
    
    if (query['$or'] && Array.isArray(query['$or'])) {
      const parsedRules: VisualRule[] = [];
      query['$or'].forEach((subQuery: any) => {
        if (subQuery && typeof subQuery === 'object') {
          Object.entries(subQuery).forEach(([field, value]) => {
            parsedRules.push(...parseFieldQuery(field, value));
          });
        }
      });
      return { rules: parsedRules, matchType: 'or' };
    }
    
    const parsedRules: VisualRule[] = [];
    Object.entries(query).forEach(([field, value]) => {
      parsedRules.push(...parseFieldQuery(field, value));
    });
    return { rules: parsedRules, matchType: 'and' };
  } catch {
    return { rules: [], matchType: 'and' };
  }
};

const syncProjectionFromQuery = (jsonStr: string): ProjectionRule[] => {
  try {
    const query = parseShellJson(jsonStr);
    if (!query || typeof query !== 'object' || Array.isArray(query)) {
      return [];
    }
    const rules: ProjectionRule[] = [];
    Object.entries(query).forEach(([field, val]) => {
      rules.push({
        id: Math.random().toString(36).substr(2, 9),
        field,
        include: val === 1 || val === true
      });
    });
    return rules;
  } catch {
    return [];
  }
};

const syncSortFromQuery = (jsonStr: string): SortRule[] => {
  try {
    const query = parseShellJson(jsonStr);
    if (!query || typeof query !== 'object' || Array.isArray(query)) {
      return [];
    }
    const rules: SortRule[] = [];
    Object.entries(query).forEach(([field, val]) => {
      rules.push({
        id: Math.random().toString(36).substr(2, 9),
        field,
        direction: val === -1 ? -1 : 1
      });
    });
    return rules;
  } catch {
    return [];
  }
};

/** A results-grid cell sent to the find query from the grid's context menu.
 *  `field` is a dotted query path; `value` is the cell's value, for the two
 *  filter kinds. */
export type CellQueryAction =
  | { kind: 'filter' | 'exclude'; field: string; value: unknown }
  | { kind: 'project' | 'sortAsc' | 'sortDesc'; field: string };

export interface DocumentViewerContextType {
  handleExplain: () => void;
  explainLoading: boolean;
  /** Adds a cell to the find query's filter, projection or sort. Absent while
   *  the tab is building an aggregation, which has no such fields. */
  addCellToQuery?: (action: CellQueryAction) => void;
}

export const DocumentViewerContext = React.createContext<DocumentViewerContextType | null>(null);

export const DocumentViewer: React.FC<DocumentViewerProps> = ({
  connectionId,
  connectionName,
  // Defaults to the display name, which is what these stores were keyed on
  // before this prop existed — so a caller that has no opinion gets exactly the
  // old behaviour rather than a silently different one.
  queryStoreKey,
  ephemeral = false,
  connectionUser,
  databaseName,
  collectionName,
  onExecute,
  onExecuteAggregate,
  onPreviewAggregate,
  onExplain,
  onExplainAggregate,
  onOpenShell,
  onOpenExport,
  onImport,
  explainBlocked,
  aggregateBlocked,
  collationBlocked,
  loading,
  availableFields = [],
  initialBuilderState = DEFAULT_BUILDER_STATE,
  onBuilderStateChange,
  pagerRequest,
  chatSessionKey,
  aiChatId,
  onAIChatIdChange,
  initialChatMessages = [],
  onChatMessagesChange,
  initialAIHelperOpen,
  onAIHelperOpenChange,
  children
}) => {
  const { prompt, toast } = useDialogs();
  const { t } = useTranslation('common');
  const { t: td } = useTranslation('documents');
  const { schema } = useCollectionSchema(connectionId, databaseName, collectionName);
  const behavior = useBehaviorSettings();
  const [filterQuery, setFilterQuery] = useState(initialBuilderState.filterQuery);
  const [projectionQuery, setProjectionQuery] = useState(initialBuilderState.projectionQuery);
  const [sortQuery, setSortQuery] = useState(initialBuilderState.sortQuery);
  const [limit, setLimit] = useState(initialBuilderState.limit);
  const [skip, setSkip] = useState(initialBuilderState.skip);
  const [collation, setCollation] = useState(initialBuilderState.collation);
  /** The last argument of every run: there only when a collation is chosen. */
  const compare = collation ? [collation] : [];

  // One-way resync from the pager, and ONLY from the pager. The ref starts at
  // the revision present on mount, so mounting never applies — otherwise
  // switching tabs would overwrite a restored-but-unrun edit. Everything else
  // that changes the executed query leaves these fields alone.
  //
  // Only the page size follows the pager. `skip` deliberately does not: it is
  // the query's own starting offset, so paging to page 3 and pressing Run
  // starts again from the first page instead of re-running page 3.
  const appliedPagerRevision = useRef(pagerRequest?.revision);
  useEffect(() => {
    if (!pagerRequest || pagerRequest.revision === appliedPagerRevision.current) return;
    appliedPagerRevision.current = pagerRequest.revision;
    setLimit(String(pagerRequest.limit));
  }, [pagerRequest]);
  const [explainLoading, setExplainLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [savedQueries, setSavedQueries] = useState<SavedQuery[]>([]);
  const [queryHistory, setQueryHistory] = useState<HistoryEntry[]>([]);
  const [favoriteItems, setFavoriteItems] = useState<FavoriteItem[]>(() => loadFavoriteItems());

  useEffect(() => {
    const onFavorites = () => setFavoriteItems(loadFavoriteItems());
    window.addEventListener(FAVORITES_CHANGED_EVENT, onFavorites);
    return () => window.removeEventListener(FAVORITES_CHANGED_EVENT, onFavorites);
  }, []);

  const queryFavoriteEntry = (sq: SavedQuery): FavoriteItem => ({
    kind: 'query',
    connectionName,
    db: databaseName,
    collection: collectionName,
    queryId: sq.id,
    label: sq.name,
  });

  const isQueryFavorited = (sq: SavedQuery): boolean =>
    isItemFavorited(favoriteItems, queryFavoriteEntry(sq));

  // The stores were keyed on the display name before this prop existed, so a
  // caller with no opinion keeps exactly the old behaviour.
  const storeKey = queryStoreKey ?? connectionName;
  // Favourites are keyed on the display name while the query itself lives under
  // `storeKey`, so on a trial session the two never meet: the favourite is born
  // pointing at nothing, reports the query as gone the moment it is followed,
  // and could not survive a restart anyway (#369 review).
  const canFavoriteQueries = !ephemeral;

  const refreshStoredQueries = React.useCallback(async () => {
    try {
      const cq = await loadCollectionQueries(storeKey, databaseName, collectionName);
      setSavedQueries(cq.saved ?? []);
      setQueryHistory(cq.history ?? []);
    } catch {
      // Best-effort: leave the lists as-is on failure.
    }
  }, [storeKey, databaseName, collectionName]);

  // Runs are recorded by App, not here, so follow the store's change event too.
  useEffect(() => {
    refreshStoredQueries();
    const onChange = () => { refreshStoredQueries(); };
    window.addEventListener(QUERIES_CHANGED_EVENT, onChange);
    return () => window.removeEventListener(QUERIES_CHANGED_EVENT, onChange);
  }, [refreshStoredQueries]);

  // Query mode: traditional find vs aggregate pipeline
  const [queryMode, setQueryMode] = useState<'find' | 'aggregate'>(initialBuilderState.queryMode);
  const [stages, setStages] = useState<PipelineStage[]>(initialBuilderState.stages);
  const [optionsOpen, setOptionsOpen] = useState<boolean | undefined>(initialBuilderState.optionsOpen);

  // The parent passes a new arrow on every render, and each report is mirrored
  // to the backend. Reading it through a ref reports changes to the state only.
  const onBuilderStateChangeRef = useRef(onBuilderStateChange);
  onBuilderStateChangeRef.current = onBuilderStateChange;
  useEffect(() => {
    onBuilderStateChangeRef.current?.({
      queryMode,
      filterQuery,
      sortQuery,
      projectionQuery,
      limit,
      skip,
      stages,
      collation,
      optionsOpen,
    });
  }, [queryMode, filterQuery, sortQuery, projectionQuery, limit, skip, stages, collation, optionsOpen]);

  // AI chat assistant. Open/close is per TAB (App owns it, so two tabs on one
  // collection can differ), but it also seeds from — and writes through to —
  // the per-collection store, which is what makes the panel come back open
  // after an app restart. The transcript itself is handled the same way inside
  // AIChatPanel; see its `historyKey` prop.
  const aiOpenPrefKey = `mqlens-ai-open::editor::${storeKey}::${databaseName}::${collectionName}`;
  const [isAIHelperOpen, setIsAIHelperOpenState] = useState(
    // `initialAIHelperOpen` is the TAB's answer and wins when it has one. On the
    // first mount after a restart the tab cache is empty and the prop is
    // undefined — not `false` — so the remembered preference can still apply.
    () => initialAIHelperOpen ?? localStorage.getItem(aiOpenPrefKey) === 'true'
  );
  const setIsAIHelperOpen = (open: boolean) => {
    setIsAIHelperOpenState(open);
    onAIHelperOpenChange?.(open);
    // Whether the panel is showing is a UI preference, like its width — kept
    // next to it in localStorage rather than in the conversation store, which
    // holds conversations.
    try {
      localStorage.setItem(aiOpenPrefKey, String(open));
    } catch {
      /* best-effort */
    }
  };

  // Pipeline undo/redo: every stage mutation goes through commitStages, which
  // snapshots the previous list. Keystroke-level content edits coalesce via a
  // key so undo steps back over whole edits, not single characters.
  const stagesPast = useRef<PipelineStage[][]>([]);
  const stagesFuture = useRef<PipelineStage[][]>([]);
  const lastStageEditRef = useRef<string | null>(null);
  const commitStages = (next: PipelineStage[], coalesceKey?: string) => {
    if (!coalesceKey || lastStageEditRef.current !== coalesceKey) {
      stagesPast.current = [...stagesPast.current.slice(-99), stages];
      stagesFuture.current = [];
    }
    lastStageEditRef.current = coalesceKey ?? null;
    setStages(next);
  };
  const undoStages = () => {
    const prev = stagesPast.current.pop();
    if (!prev) return;
    stagesFuture.current.push(stages);
    lastStageEditRef.current = null;
    setStages(prev);
  };
  const redoStages = () => {
    const next = stagesFuture.current.pop();
    if (!next) return;
    stagesPast.current.push(stages);
    lastStageEditRef.current = null;
    setStages(next);
  };

  const addStage = () => {
    const newStage = {
      id: newStageId(),
      operator: '$match',
      content: '{\n  \n}'
    };
    commitStages([...stages, newStage]);
  };

  const removeStage = (id: string) => {
    commitStages(stages.filter(s => s.id !== id));
  };

  const updateStageOperator = (id: string, operator: string) => {
    commitStages(stages.map(s => s.id === id
      ? {
          ...s,
          operator,
          // Seed the new operator's starter body unless the user already wrote one.
          content: isUntouchedStageBody(s.content) ? (STAGE_BODY_TEMPLATES[operator] ?? '{\n  \n}') : s.content,
        }
      : s));
  };

  const updateStageContent = (id: string, content: string) => {
    commitStages(stages.map(s => s.id === id ? { ...s, content } : s), `content:${id}`);
  };

  const toggleStageDisabled = (id: string) => {
    commitStages(stages.map(s => s.id === id ? { ...s, disabled: !s.disabled } : s));
  };

  // Collapse is visual only — collapsed stages still run.
  const toggleStageCollapsed = (id: string) => {
    commitStages(stages.map(s => s.id === id ? { ...s, collapsed: !s.collapsed } : s));
  };

  // $lookup form helper: read/write the four common parameters directly in the
  // stage body so the user doesn't have to hand-edit the JSON.
  const lookupFieldValue = (stage: PipelineStage, key: string): string => {
    try {
      const body = parseShellJson(stage.content);
      return body && typeof body === 'object' && typeof (body as Record<string, unknown>)[key] === 'string'
        ? (body as Record<string, string>)[key]
        : '';
    } catch {
      return '';
    }
  };
  const updateLookupField = (id: string, key: string, value: string) => {
    const stage = stages.find(s => s.id === id);
    if (!stage) return;
    let body: Record<string, unknown> = {};
    try {
      const parsed = parseShellJson(stage.content);
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) body = parsed as Record<string, unknown>;
    } catch { /* unparseable body — rebuild from the form */ }
    body[key] = value;
    commitStages(
      stages.map(s => s.id === id ? { ...s, content: JSON.stringify(body, null, 2) } : s),
      `lookup:${id}:${key}`,
    );
  };

  // Drag-to-reorder: header is the drag handle; dropping on a stage moves the
  // dragged stage to that position.
  const [dragStageIndex, setDragStageIndex] = useState<number | null>(null);

  // Picking a stage operator hands focus to that stage's editor: the editor at
  // that position gets a new token, and focuses on the change. Keyed by
  // position like the stage cards, so a reorder or delete changes no editor's
  // token; keyed by stage id, a moved stage's editor would take focus again.
  const [stageEditorFocus, setStageEditorFocus] = useState({ index: -1, n: 0 });
  const stageOperatorOptions = STAGE_OPERATORS.flatMap(({ labelKey, stages: groupStages }) =>
    groupStages.map(op => ({
      value: op,
      label: op,
      hint: td(`documentViewer.pipeline.stageDescriptions.${op.slice(1)}`),
      group: td(labelKey),
    })));
  const dropStageAt = (target: number) => {
    if (dragStageIndex === null || dragStageIndex === target) { setDragStageIndex(null); return; }
    const next = [...stages];
    const [moved] = next.splice(dragStageIndex, 1);
    next.splice(target, 0, moved);
    commitStages(next);
    setDragStageIndex(null);
  };

  // Run the pipeline truncated after `index` (enabled stages only) — a quick
  // preview of what the data looks like at that point.
  const runToStage = (index: number) => {
    setError(null);
    try {
      const pipeline = stages.slice(0, index + 1)
        .filter(s => !s.disabled && s.content.trim())
        .map(s => ({ [s.operator]: parseShellJson(s.content) }));
      onExecuteAggregate?.(pipeline, ...compare);
    } catch (e: any) {
      setError(
        // Our own parse failures carry a code and get a translated message;
        // errors from the underlying parser only have an English message.
        shellDocErrorKey(e)
          ? td(shellDocErrorKey(e)!, shellDocErrorParams(e))
          : td('documentViewer.errors.invalidJsonSyntax', { message: e.message }),
      );
    }
  };

  // Per-stage preview: the first PREVIEW_LIMIT documents going into a stage and
  // coming out of it, side by side, run apart from the results grid. Keyed by
  // stage id; a key present means the panel is open.
  // ponytail: a preview is a snapshot, re-run with its refresh button; add a
  // debounced re-run on edit if people expect it to follow typing.
  const [stagePreviews, setStagePreviews] = useState<Record<string, StagePreview>>({});
  const previewRuns = useRef<Record<string, number>>({});
  const runStagePreview = async (index: number) => {
    const stage = stages[index];
    if (!onPreviewAggregate || !stage) return;
    const run = (previewRuns.current[stage.id] ?? 0) + 1;
    previewRuns.current[stage.id] = run;
    setStagePreviews(prev => ({ ...prev, [stage.id]: { ...prev[stage.id], loading: true, error: undefined } }));
    let next: StagePreview;
    try {
      const upTo = (end: number) => [
        ...stages.slice(0, end)
          .filter(s => !s.disabled && s.content.trim())
          .map(s => ({ [s.operator]: parseShellJson(s.content) })),
        { $limit: PREVIEW_LIMIT },
      ];
      const [input, output] = await Promise.all([
        onPreviewAggregate(upTo(index), ...compare),
        onPreviewAggregate(upTo(index + 1), ...compare),
      ]);
      // ponytail: only $sample is flagged; $rand in an expression also differs per run.
      const sampled = stages.slice(0, index).some(s => !s.disabled && s.operator === '$sample');
      next = { loading: false, input, output, sampled };
    } catch (e: any) {
      next = {
        loading: false,
        error: shellDocErrorKey(e)
          ? td(shellDocErrorKey(e)!, shellDocErrorParams(e))
          : String(e?.message ?? e),
      };
    }
    // A later refresh, or closing the panel, wins over this one.
    if (previewRuns.current[stage.id] !== run) return;
    setStagePreviews(prev => (stage.id in prev ? { ...prev, [stage.id]: next } : prev));
  };
  const toggleStagePreview = (index: number) => {
    const id = stages[index]?.id;
    if (!id) return;
    if (id in stagePreviews) {
      previewRuns.current[id] = (previewRuns.current[id] ?? 0) + 1;
      setStagePreviews(({ [id]: _closed, ...rest }) => rest);
    } else {
      void runStagePreview(index);
    }
  };

  const moveStageUp = (index: number) => {
    if (index === 0) return;
    const next = [...stages];
    [next[index - 1], next[index]] = [next[index], next[index - 1]];
    commitStages(next);
  };

  const moveStageDown = (index: number) => {
    if (index === stages.length - 1) return;
    const next = [...stages];
    [next[index], next[index + 1]] = [next[index + 1], next[index]];
    commitStages(next);
  };

  // Apply a generated query to the editor; auto-switch to aggregation mode for pipelines.
  const handleInsertQuery = (query: GeneratedQuery) => {
    // The whole query is replaced, so one without a collation has none.
    setCollation(query.collation);
    if (query.queryType === 'aggregate') {
      const pipeline = query.pipeline && query.pipeline.length > 0 ? query.pipeline : [{ $match: {} }];
      commitStages(stagesFromPipeline(pipeline));
      setQueryMode('aggregate');
      toast(t('toast.aggregationPipelineApplied'), 'success');
    } else {
      // Empty parts show as a blank field (not "{}"), matching the default.
      const jsonOrBlank = (v: unknown) => {
        const s = JSON.stringify(v ?? {}, null, 2);
        return s === '{}' ? '' : s;
      };
      setFilterQuery(jsonOrBlank(query.filter));
      setSortQuery(jsonOrBlank(query.sort));
      if (query.projection !== undefined) {
        setProjectionQuery(jsonOrBlank(query.projection));
      }
      setQueryMode('find');
      toast(t('toast.queryAppliedToEditor'), 'success');
    }
  };

  // Insert the generated query into the editor, then execute it immediately.
  const handleInsertAndRunQuery = (query: GeneratedQuery) => {
    handleInsertQuery(query);
    if (query.queryType === 'aggregate') {
      const pipeline =
        query.pipeline && query.pipeline.length > 0
          ? (query.pipeline as Record<string, unknown>[])
          : [{ $match: {} }];
      onExecuteAggregate?.(pipeline, ...(query.collation ? [query.collation] : []));
    } else {
      onExecute({
        filter: JSON.stringify(query.filter ?? {}),
        sort: JSON.stringify(query.sort ?? {}),
        projection: JSON.stringify(query.projection ?? {}),
        // The tab's page size, as Run would use: a fixed 50 here reset the
        // pager while the limit field went on showing the tab's own value.
        limit: Number(limit) || getBehaviorSettings().pageSize,
        skip: 0,
        ...(query.collation && { collation: query.collation }),
      });
    }
  };

  // Valid exactly when Run would accept it: stage bodies are mongosh syntax.
  const isValidStageBody = (text: string) => {
    try {
      parseShellJson(text);
      return true;
    } catch {
      return false;
    }
  };

  // Visual Query Builder State
  const [isQueryBuilderOpen, setIsQueryBuilderOpen] = useState(false);
  const [rules, setRules] = useState<VisualRule[]>([]);
  const [queryMatchType, setQueryMatchType] = useState<'and' | 'or'>('and');
  
  const [projectionRules, setProjectionRules] = useState<ProjectionRule[]>([]);
  const [sortRules, setSortRules] = useState<SortRule[]>([]);
  
  const [isQueryEnabled, setIsQueryEnabled] = useState(true);
  const [isProjectionEnabled, setIsProjectionEnabled] = useState(true);
  const [isSortEnabled, setIsSortEnabled] = useState(true);
  
  const wasOpenRef = React.useRef(false);
  const rulesRef = React.useRef(rules);
  const queryMatchTypeRef = React.useRef(queryMatchType);
  const projectionRulesRef = React.useRef(projectionRules);
  const sortRulesRef = React.useRef(sortRules);
  rulesRef.current = rules;
  queryMatchTypeRef.current = queryMatchType;
  projectionRulesRef.current = projectionRules;
  sortRulesRef.current = sortRules;

  // Autocomplete field list = top-level keys seen in the results PLUS the
  // schema analyzer's dotted nested paths (usage.total, usage.featureTypeGroup,
  // …), so nested keys are suggested too. De-duped, order: results first.
  const fields = useMemo(() => {
    const set = new Set<string>(availableFields);
    for (const key of schema.keys()) set.add(key);
    return set.size > 0 ? [...set] : ['_id'];
  }, [availableFields, schema]);

  // Validation states
  const [isFilterValid, setIsFilterValid] = useState(true);
  const [isProjectionValid, setIsProjectionValid] = useState(true);
  const [isSortValid, setIsSortValid] = useState(true);

  // The reason, not just the fact. A query that fails on a character the user
  // cannot see — a smart quote, a zero-width space pasted in from a browser —
  // reads as correct on screen, and a bare "Invalid query" gives them nothing
  // to act on.
  const [filterError, setFilterError] = useState<string | null>(null);
  // The query is fine and will run, but it does not mean quite what it says —
  // a regex flag BSON cannot carry was dropped on the way to the server. Kept
  // separate from `filterError` so it never blocks Run.
  const [filterNotice, setFilterNotice] = useState<string | null>(null);

  useEffect(() => {
    try {
      const notices: ShellDocNotices = { droppedRegexFlags: [] };
      // A bare ObjectId is not a document, but Run turns it into an _id lookup.
      const isIdSearch = behavior.defaultIdSearch && bareObjectIdFilter(filterQuery) !== null;
      if (filterQuery.trim() && !isIdSearch) {
        parseQueryObject(filterQuery, notices);
      }
      setIsFilterValid(true);
      setFilterError(null);
      setFilterNotice(
        notices.droppedRegexFlags.length
          ? td('documentViewer.notices.regexFlagsIgnored', {
              flags: notices.droppedRegexFlags.join(', '),
            })
          : null
      );
    } catch (err) {
      setIsFilterValid(false);
      setFilterNotice(null);
      // Our own parse failures carry a code and have a translated message;
      // only the underlying parser's errors are stuck in English. Same rule
      // the Run and Explain paths follow.
      const key = shellDocErrorKey(err);
      setFilterError(
        key ? td(key, shellDocErrorParams(err)) : err instanceof Error ? err.message : String(err)
      );
    }
    // `td` too: switching the interface language re-renders this component but
    // would not re-run the effect, leaving an existing tooltip frozen in the
    // old language while everything around it changed.
  }, [filterQuery, td, behavior.defaultIdSearch]);

  useEffect(() => {
    try {
      if (projectionQuery.trim()) {
        parseQueryObject(projectionQuery);
      }
      setIsProjectionValid(true);
    } catch {
      setIsProjectionValid(false);
    }
  }, [projectionQuery]);

  useEffect(() => {
    try {
      if (sortQuery.trim()) {
        parseQueryObject(sortQuery);
      }
      setIsSortValid(true);
    } catch {
      setIsSortValid(false);
    }
  }, [sortQuery]);

  // Reset query builder on collection change
  useEffect(() => {
    setIsQueryBuilderOpen(false);
    setRules([]);
    setProjectionRules([]);
    setSortRules([]);
    setIsQueryEnabled(true);
    setIsProjectionEnabled(true);
    setIsSortEnabled(true);
    wasOpenRef.current = false;
  }, [collectionName]);

  const syncFilterRulesFromInput = (json: string) => {
    try {
      const synced = syncRulesFromQuery(json);
      if (synced.rules.length > 0) {
        rulesRef.current = synced.rules;
        queryMatchTypeRef.current = synced.matchType;
        setRules(synced.rules);
        setQueryMatchType(synced.matchType);
        setIsQueryEnabled(true);
      } else if ((json.trim() === '{}' || !json.trim())) {
        rulesRef.current = [];
        setRules([]);
        setIsQueryEnabled(false);
      }
    } catch {
      // Ignore invalid JSON while user is typing
    }
  };

  const syncProjectionRulesFromInput = (json: string) => {
    try {
      const synced = syncProjectionFromQuery(json);
      if (synced.length > 0) {
        projectionRulesRef.current = synced;
        setProjectionRules(synced);
        setIsProjectionEnabled(true);
      } else if ((json.trim() === '{}' || !json.trim())) {
        projectionRulesRef.current = [];
        setProjectionRules([]);
        setIsProjectionEnabled(false);
      }
    } catch {
      // Ignore invalid JSON while user is typing
    }
  };

  const syncSortRulesFromInput = (json: string) => {
    try {
      const synced = syncSortFromQuery(json);
      if (synced.length > 0) {
        sortRulesRef.current = synced;
        setSortRules(synced);
        setIsSortEnabled(true);
      } else if ((json.trim() === '{}' || !json.trim())) {
        sortRulesRef.current = [];
        setSortRules([]);
        setIsSortEnabled(false);
      }
    } catch {
      // Ignore invalid JSON while user is typing
    }
  };

  // Enable bidirectional sync after the open-render manual sync completes.
  useEffect(() => {
    if (isQueryBuilderOpen) {
      wasOpenRef.current = true;
    }
  }, [isQueryBuilderOpen]);

  // Query/Filter CRUD Handlers
  const addRule = () => {
    const newRule: VisualRule = {
      id: Math.random().toString(36).substr(2, 9),
      field: fields[0] || '_id',
      operator: '$eq',
      value: ''
    };
    const newRules = [...rulesRef.current, newRule];
    rulesRef.current = newRules;
    setRules(newRules);
    setIsQueryEnabled(true);
    setFilterQuery(compileRulesToQuery(newRules, queryMatchTypeRef.current));
  };

  const updateRule = (id: string, updates: Partial<VisualRule>) => {
    const newRules = rulesRef.current.map(r => {
      if (r.id === id) {
        const updated = { ...r, ...updates };
        if (updates.field === '__custom__') {
          updated.field = '';
        }
        if (updates.operator && updated.kind === 'date' && !DATE_OPERATORS.has(updates.operator)) {
          updated.kind = undefined;
          updated.value = '';
        }
        if (updates.operator === '$exists' && updated.value !== 'true' && updated.value !== 'false') {
          updated.value = 'true';
        }
        return updated;
      }
      return r;
    });
    rulesRef.current = newRules;
    setRules(newRules);
    setIsQueryEnabled(true);
    setFilterQuery(compileRulesToQuery(newRules, queryMatchTypeRef.current));
  };

  const updateQueryMatchType = (newType: 'and' | 'or') => {
    queryMatchTypeRef.current = newType;
    setQueryMatchType(newType);
    setIsQueryEnabled(true);
    setFilterQuery(compileRulesToQuery(rulesRef.current, newType));
  };

  const deleteRule = (id: string) => {
    const newRules = rulesRef.current.filter(r => r.id !== id);
    rulesRef.current = newRules;
    setRules(newRules);
    setIsQueryEnabled(true);
    setFilterQuery(compileRulesToQuery(newRules, queryMatchTypeRef.current));
  };

  const clearAllRules = () => {
    rulesRef.current = [];
    setRules([]);
    setFilterQuery('');
  };

  // Projection CRUD Handlers
  const addProjectionRule = () => {
    const newRule: ProjectionRule = {
      id: Math.random().toString(36).substr(2, 9),
      field: fields[0] || '_id',
      include: true
    };
    const newRules = [...projectionRulesRef.current, newRule];
    projectionRulesRef.current = newRules;
    setProjectionRules(newRules);
    setIsProjectionEnabled(true);
    setProjectionQuery(compileProjectionRules(newRules));
  };

  const updateProjectionRule = (id: string, updates: Partial<ProjectionRule>) => {
    const newRules = projectionRulesRef.current.map(r => {
      if (r.id === id) {
        const updated = { ...r, ...updates };
        if (updates.field === '__custom__') {
          updated.field = '';
        }
        return updated;
      }
      return r;
    });
    projectionRulesRef.current = newRules;
    setProjectionRules(newRules);
    setIsProjectionEnabled(true);
    setProjectionQuery(compileProjectionRules(newRules));
  };

  const deleteProjectionRule = (id: string) => {
    const newRules = projectionRulesRef.current.filter(r => r.id !== id);
    projectionRulesRef.current = newRules;
    setProjectionRules(newRules);
    setIsProjectionEnabled(true);
    setProjectionQuery(compileProjectionRules(newRules));
  };

  const clearAllProjectionRules = () => {
    projectionRulesRef.current = [];
    setProjectionRules([]);
    setProjectionQuery('');
  };

  // Sort CRUD Handlers
  const addSortRule = () => {
    const newRule: SortRule = {
      id: Math.random().toString(36).substr(2, 9),
      field: fields[0] || '_id',
      direction: 1
    };
    const newRules = [...sortRulesRef.current, newRule];
    sortRulesRef.current = newRules;
    setSortRules(newRules);
    setIsSortEnabled(true);
    setSortQuery(compileSortRules(newRules));
  };

  const updateSortRule = (id: string, updates: Partial<SortRule>) => {
    const newRules = sortRulesRef.current.map(r => {
      if (r.id === id) {
        const updated = { ...r, ...updates };
        if (updates.field === '__custom__') {
          updated.field = '';
        }
        return updated;
      }
      return r;
    });
    sortRulesRef.current = newRules;
    setSortRules(newRules);
    setIsSortEnabled(true);
    setSortQuery(compileSortRules(newRules));
  };

  const deleteSortRule = (id: string) => {
    const newRules = sortRulesRef.current.filter(r => r.id !== id);
    sortRulesRef.current = newRules;
    setSortRules(newRules);
    setIsSortEnabled(true);
    setSortQuery(compileSortRules(newRules));
  };

  const clearAllSortRules = () => {
    sortRulesRef.current = [];
    setSortRules([]);
    setSortQuery('');
  };

  // Section Toggle Handlers
  const handleToggleQueryEnabled = (checked: boolean) => {
    if (checked) {
      setIsQueryEnabled(true);
      setFilterQuery(compileRulesToQuery(rulesRef.current, queryMatchTypeRef.current));
    } else {
      setFilterQuery('');
      setIsQueryEnabled(false);
    }
  };

  const handleToggleProjectionEnabled = (checked: boolean) => {
    if (checked) {
      setIsProjectionEnabled(true);
      setProjectionQuery(compileProjectionRules(projectionRulesRef.current));
    } else {
      setProjectionQuery('');
      setIsProjectionEnabled(false);
    }
  };

  const handleToggleSortEnabled = (checked: boolean) => {
    if (checked) {
      setIsSortEnabled(true);
      setSortQuery(compileSortRules(sortRulesRef.current));
    } else {
      setSortQuery('');
      setIsSortEnabled(false);
    }
  };

  // Flash a notification via the global toast stack. `key` is a common:toast.*
  // translation key (interpolated with `options`), not pre-formatted text.
  const notify = (key: string, kind: 'success' | 'error' | 'info' = 'success', options?: Record<string, unknown>) => {
    toast(t(key, options), kind);
  };

  // What Save and Set default store. The filter goes through the same ObjectId
  // conveniences as Run, so a search saved before it was ever run means what it
  // will mean when it runs; the field is rewritten to match, as on Run.
  const currentBuilderQuery = (): GeneratedQuery => {
    let filter = filterQuery;
    if (queryMode === 'find') {
      try {
        filter = resolveFindFilter(filterQuery, schema, behavior).text;
        if (filter !== filterQuery) setFilterQuery(filter);
      } catch {
        // Not a valid filter: stored as builderStateToQuery reads it.
      }
    }
    return builderStateToQuery({ queryMode, filterQuery: filter, sortQuery, projectionQuery, limit, skip, stages, collation });
  };

  const handleSaveQuery = async (alsoFavorite = false) => {
    const name = await prompt({
      title: td('documentViewer.dialogs.saveQuery.title'),
      message: td('documentViewer.dialogs.saveQuery.message'),
      placeholder: td('documentViewer.dialogs.saveQuery.placeholder'),
      validate: (v) => (v.trim() ? null : td('documentViewer.dialogs.saveQuery.nameRequired')),
    });
    if (!name?.trim()) return;
    try {
      await saveQuery(storeKey, databaseName, collectionName, name.trim(), currentBuilderQuery());
      await refreshStoredQueries();
      if (alsoFavorite && !canFavoriteQueries) {
        notify('toast.favoriteNeedsSavedConnection', 'error');
      } else if (alsoFavorite) {
        const cq = await loadCollectionQueries(storeKey, databaseName, collectionName);
        const saved = (cq.saved ?? []).find((s) => s.name === name.trim());
        if (saved) {
          toggleFavoriteItem(favoriteItems, queryFavoriteEntry(saved));
          setFavoriteItems(loadFavoriteItems());
        }
      }
      notify(
        alsoFavorite && canFavoriteQueries ? 'toast.querySavedAndFavorited' : 'toast.querySaved',
        'success',
        { name: name.trim() },
      );
    } catch (e: any) {
      notify('toast.couldNotSaveQuery', 'error', { detail: e?.message || e });
    }
  };

  const handleToggleQueryFavorite = (sq: SavedQuery) => {
    if (!canFavoriteQueries) {
      notify('toast.favoriteNeedsSavedConnection', 'error');
      return;
    }
    setFavoriteItems((prev) => toggleFavoriteItem(prev, queryFavoriteEntry(sq)));
  };

  const handleLoadSaved = (saved: SavedQuery) => {
    handleInsertQuery(saved.query);
  };

  const handleDeleteSaved = async (id: string) => {
    try {
      await deleteSavedQuery(storeKey, databaseName, collectionName, id);
      await refreshStoredQueries();
      notify('toast.savedQueryDeleted', 'success');
    } catch (e: any) {
      notify('toast.couldNotDeleteQuery', 'error', { detail: e?.message || e });
    }
  };

  const handleSetDefault = async () => {
    try {
      await setDefaultQuery(storeKey, databaseName, collectionName, currentBuilderQuery());
      notify('toast.defaultQuerySet');
    } catch (e: any) {
      notify('toast.couldNotSetDefault', 'error', { detail: e?.message || e });
    }
  };

  const handleClearDefault = async () => {
    try {
      await setDefaultQuery(storeKey, databaseName, collectionName, null);
      notify('toast.defaultQueryCleared');
    } catch (e: any) {
      notify('toast.couldNotClearDefault', 'error', { detail: e?.message || e });
    }
  };

  const handleApplyHistory = (entry: HistoryEntry) => {
    handleInsertQuery(entry.query);
  };

  // Build the aggregation pipeline array from the builder's non-empty stages.
  // Shared by Run and Explain so both act on the full pipeline.
  const buildAggregatePipeline = (): Record<string, unknown>[] =>
    stages
      .filter(stage => !stage.disabled && stage.content.trim())
      .map(stage => ({ [stage.operator]: parseShellJson(stage.content) }));

  // In find mode, block Run/Enter while any active field is invalid so a
  // half-typed query never reaches the backend (which would surface a cryptic
  // BSON error). Aggregate stages are validated inside handleRun's try/catch.
  const canRun =
    queryMode === 'aggregate'
      ? true
      : isFilterValid && isSortValid && (!isProjectionEnabled || isProjectionValid);

  // The filter as it will execute: parsed, with the Settings → Behavior
  // ObjectId conveniences applied. When one of them changed the query, the
  // field is rewritten to match, so what is on screen (and what Save, Copy and
  // the pager reuse) is what ran. The visual builder's rules are left as typed.
  const resolveFilter = (): Record<string, unknown> => {
    const resolved = resolveFindFilter(filterQuery, schema, behavior);
    if (resolved.text !== filterQuery) setFilterQuery(resolved.text);
    return resolved.filter;
  };

  const handleRun = () => {
    if (!canRun) return;
    setError(null);
    try {
      if (queryMode === 'find') {
        const parsedFilter = resolveFilter();
        const parsedSort = sortQuery.trim() ? parseQueryObject(sortQuery) : {};
        // Only send a projection when the user has enabled one.
        const parsedProjection =
          isProjectionEnabled && projectionQuery.trim() && projectionQuery.trim() !== '{}'
            ? parseQueryObject(projectionQuery)
            : {};

        onExecute({
          filter: JSON.stringify(parsedFilter),
          sort: JSON.stringify(parsedSort),
          projection: JSON.stringify(parsedProjection),
          limit: Number(limit) || getBehaviorSettings().pageSize,
          skip: Number(skip) || 0,
          ...(collation && { collation }),
        });
      } else {
        // The real pipeline, so every stage ($group, $count, $unwind, …) executes
        // rather than being collapsed into a find().
        onExecuteAggregate?.(buildAggregatePipeline(), ...compare);
      }
    } catch (e: any) {
      setError(
        // Our own parse failures carry a code and get a translated message;
        // errors from the underlying parser only have an English message.
        shellDocErrorKey(e)
          ? td(shellDocErrorKey(e)!, shellDocErrorParams(e))
          : td('documentViewer.errors.invalidJsonSyntax', { message: e.message }),
      );
    }
  };

  const buildShellCommand = () => {
    const dbRef = `db.${collectionRef(collectionName)}`;

    if (queryMode === 'aggregate') {
      const pipeline = stages
        .filter((stage) => !stage.disabled && stage.content.trim())
        .map((stage) => {
          try {
            return { [stage.operator]: parseShellJson(stage.content) };
          } catch {
            return { [stage.operator]: stage.content };
          }
        });
      return `${dbRef}.aggregate(${JSON.stringify(pipeline.length ? pipeline : [{ $match: {} }], null, 2)}${collation ? `, { collation: ${JSON.stringify(collation)} }` : ''})`;
    }

    let parsedFilter: unknown = {};
    let parsedProjection: unknown = {};
    let parsedSort: unknown = {};
    try { parsedFilter = filterQuery.trim() ? parseShellJson(filterQuery) : {}; } catch { parsedFilter = filterQuery; }
    try { parsedProjection = projectionQuery.trim() ? parseShellJson(projectionQuery) : {}; } catch { parsedProjection = projectionQuery; }
    try { parsedSort = sortQuery.trim() ? parseShellJson(sortQuery) : {}; } catch { parsedSort = sortQuery; }

    const projectionPart =
      parsedProjection && typeof parsedProjection === 'object' && Object.keys(parsedProjection as Record<string, unknown>).length > 0
        ? `, ${JSON.stringify(parsedProjection)}`
        : '';
    const sortPart =
      parsedSort && typeof parsedSort === 'object' && Object.keys(parsedSort as Record<string, unknown>).length > 0
        ? `.sort(${JSON.stringify(parsedSort)})`
        : '';

    return `${dbRef}.find(${JSON.stringify(parsedFilter)}${projectionPart})${collation ? `.collation(${JSON.stringify(collation)})` : ''}${sortPart}.skip(${Number(skip) || 0}).limit(${Number(limit) || getBehaviorSettings().pageSize})`;
  };

  const handleExplain = async () => {
    if (explainBlocked) return;
    setError(null);
    setExplainLoading(true);
    try {
      if (queryMode === 'find') {
        const parsedFilter = resolveFilter();
        await onExplain(JSON.stringify(parsedFilter), ...compare);
      } else {
        // The FULL pipeline (M1), not just a collapsed $match.
        await onExplainAggregate?.(JSON.stringify(buildAggregatePipeline()), ...compare);
      }
    } catch (e: any) {
      // Explain is reachable with an invalid filter — the dropdown item has no
      // `disabled` guard, only the trigger does — so this path has to map our
      // own parse errors to a translated message like the two above it.
      const key = shellDocErrorKey(e);
      setError(key ? td(key, shellDocErrorParams(e)) : e.message || String(e));
    } finally {
      setExplainLoading(false);
    }
  };

  // The context value must keep its identity while the user types.
  //
  // The results grid consumes this context, and it arrives as `children` — a
  // subtree React would otherwise skip re-rendering when only this component's
  // own state changes. Handing over a fresh `{ handleExplain, explainLoading }`
  // on every render defeated exactly that: each keystroke gave every consumer a
  // new value, so the whole grid re-rendered per character and typing slowed in
  // proportion to how much data was loaded (#310).
  //
  // A plain useCallback would not help. `handleExplain` reads the query text,
  // so it genuinely differs on every keystroke and honest dependencies would
  // change its identity just as often. Keeping the newest implementation in a
  // ref lets the exposed function stay constant instead, leaving `explainLoading`
  // — which only flips when an explain actually runs — as the one thing that
  // can wake a consumer.
  const handleExplainRef = useRef(handleExplain);
  useEffect(() => {
    handleExplainRef.current = handleExplain;
  });
  const stableHandleExplain = React.useCallback(() => handleExplainRef.current(), []);
  // A cell from the results grid's context menu, merged into the query bar.
  // Nothing runs: the text changes and Run is left to the user, as with the
  // visual builder. An open builder is re-synced from the new text, the same
  // as when the text is typed.
  const addCellToQuery = (action: CellQueryAction) => {
    try {
      if (action.kind === 'filter' || action.kind === 'exclude') {
        // A bare ObjectId is an _id lookup when it runs; add to that query.
        const current = (behavior.defaultIdSearch && bareObjectIdFilter(filterQuery)) || filterQuery;
        const next = addFilterCondition(current, action.field, action.value, action.kind === 'filter' ? 'eq' : 'ne');
        setFilterQuery(next);
        setIsQueryEnabled(true);
        if (isQueryBuilderOpen) syncFilterRulesFromInput(next);
        return;
      }
      // Projection and sort sit in the collapsible options row; a change made
      // while it is folded away would be invisible.
      setOptionsOpen(true);
      if (action.kind === 'project') {
        const next = addProjectionField(projectionQuery, action.field);
        setProjectionQuery(next);
        // The builder's "projection" switch may be off from an earlier
        // session with it; Run sends no projection while it is.
        setIsProjectionEnabled(true);
        if (isQueryBuilderOpen) syncProjectionRulesFromInput(next);
      } else {
        const next = sortByField(action.field, action.kind === 'sortAsc' ? 1 : -1);
        setSortQuery(next);
        setIsSortEnabled(true);
        if (isQueryBuilderOpen) syncSortRulesFromInput(next);
      }
    } catch {
      // The text already there does not parse, so there is nothing to add to.
      // Left as typed rather than overwritten.
      toast(t('toast.fixQueryBeforeAdding'), 'error');
    }
  };
  const addCellToQueryRef = useRef(addCellToQuery);
  useEffect(() => {
    addCellToQueryRef.current = addCellToQuery;
  });
  const stableAddCellToQuery = React.useCallback(
    (action: CellQueryAction) => addCellToQueryRef.current(action),
    []
  );

  const documentViewerContextValue = useMemo(
    () => ({
      handleExplain: stableHandleExplain,
      explainLoading,
      addCellToQuery: queryMode === 'find' ? stableAddCellToQuery : undefined,
    }),
    [stableHandleExplain, explainLoading, queryMode, stableAddCellToQuery]
  );

  const handleClearField = (field: 'filter' | 'projection' | 'sort') => {
    if (field === 'filter') setFilterQuery('');
    if (field === 'projection') setProjectionQuery('');
    if (field === 'sort') setSortQuery('');
    const key = field === 'filter' ? 'toast.filterCleared' : field === 'projection' ? 'toast.projectionCleared' : 'toast.sortCleared';
    notify(key);
  };

  const workspaceRightPanel = isQueryBuilderOpen
    ? 'query-builder'
    : isAIHelperOpen
      ? 'ai-helper'
      : 'none';

  const workspaceDefaultLayout = useMemo((): Layout => {
    if (workspaceRightPanel === 'query-builder') {
      return { 'document-main': 70, 'query-builder': 30 };
    }
    if (workspaceRightPanel === 'ai-helper') {
      return { 'document-main': 70, 'ai-helper': 30 };
    }
    return { 'document-main': 100 };
  }, [workspaceRightPanel]);

  // Switching tabs unmounts this view, so without persistence the group fell
  // back to the fixed 70/30 above every time and the user's drag was lost.
  // `panelIds` keys the saved layout by which right-hand panel is open, so the
  // query builder and the AI helper remember their own widths instead of
  // fighting over one entry.
  const workspacePanelIds = useMemo(() => {
    if (workspaceRightPanel === 'query-builder') return ['document-main', 'query-builder'];
    if (workspaceRightPanel === 'ai-helper') return ['document-main', 'ai-helper'];
    return ['document-main'];
  }, [workspaceRightPanel]);

  // Each mounted DocumentViewer needs its own group id. Recently used tabs stay
  // mounted (#345), and react-resizable-panels looks a group up by its id, so
  // collection tabs sharing one id read and write each other's layout. Opening
  // the AI helper in one tab while another showed only the document area threw
  // "Invalid 2 panel layout: 100%", or left the helper as a sliver that could
  // not be dragged wider (#392, #379). The saved-layout key below stays shared,
  // so a width the user drags still carries over to other tabs.
  const workspaceGroupId = `document-viewer-workspace-${useId()}`;

  const { defaultLayout: savedWorkspaceLayout, onLayoutChanged: saveWorkspaceLayout } =
    useDefaultLayout({
      id: 'document-viewer-workspace',
      panelIds: workspacePanelIds,
      storage: typeof localStorage === 'undefined' ? undefined : localStorage,
    });

  // Only restore a persisted layout when it is safe for the current panel set
  // (see restorableLayout — a mismatched or sliver layout would crash the group
  // or render an invisible strip, #379).
  const safeSavedLayout = useMemo(
    () => restorableLayout(savedWorkspaceLayout, workspacePanelIds),
    [savedWorkspaceLayout, workspacePanelIds],
  );

  return (
    <div className="relative flex h-full min-h-0 flex-col min-w-0">
      
      {/* 1. Breadcrumbs Bar */}
      <div className="flex select-none items-center justify-between border-b border-border bg-muted/30 px-3.5 py-1.5 text-xs text-muted-foreground">
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          <div className={cn('inline-flex items-center gap-1', connectionUser ? 'text-primary' : 'text-muted-foreground')}>
            <User size={12} className="shrink-0" />
            <span
              className={cn('truncate font-semibold', !connectionUser && 'italic')}
              title={connectionUser ? td('documentViewer.breadcrumbs.authenticatedAs', { user: connectionUser }) : td('documentViewer.breadcrumbs.noAuthentication')}
            >
              {connectionUser || td('documentViewer.breadcrumbs.noAuth')}
            </span>
          </div>
          <ChevronRight size={10} className="shrink-0 text-muted-foreground" />

          <div className="inline-flex items-center gap-1 text-foreground">
            <Server size={12} className="shrink-0 text-primary" />
            <span className="truncate font-mono font-medium" title={connectionName}>{connectionName}</span>
          </div>
          <ChevronRight size={10} className="shrink-0 text-muted-foreground" />

          <div className="inline-flex items-center gap-1 text-foreground">
            <Database size={12} className="shrink-0 text-warning" />
            <span className="truncate font-semibold" title={databaseName}>{databaseName}</span>
          </div>
          <ChevronRight size={10} className="shrink-0 text-muted-foreground" />

          <div className="inline-flex items-center gap-1 text-foreground">
            <Layers size={12} className="shrink-0 text-success" />
            <span className="truncate font-mono font-medium" title={collectionName}>{collectionName}</span>
          </div>
        </div>
      </div>

      {/* 2. Toolbar */}
      <div className="flex select-none flex-wrap items-center justify-between gap-2 border-b border-border bg-card/50 px-3.5 py-1.5">
        <div className="flex flex-wrap items-center gap-1.5">
          <div className="flex overflow-hidden rounded-md shadow-sm">
            <Button
              onClick={handleRun}
              disabled={loading || explainLoading || !canRun}
              size="sm"
              className="h-7 rounded-r-none px-2.5 text-[11px]"
              title={!canRun ? td('documentViewer.tooltips.runDisabled') : td('documentViewer.tooltips.executeQuery', { shortcut: formatShortcut(shortcutById('run-query')!) })}
            >
              <Play size={11} fill="currentColor" />
              {td('documentViewer.actions.run')}
            </Button>
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button
                  disabled={loading || explainLoading}
                  size="sm"
                  variant="default"
                  className="h-7 rounded-l-none border-l border-primary-foreground/20 px-1.5"
                >
                  <ChevronDown size={10} />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start" className="min-w-[120px]">
                <DropdownMenuItem onClick={handleRun}>
                  <Play size={11} />
                  {td('documentViewer.actions.runQuery')}
                </DropdownMenuItem>
                <DropdownMenuItem onClick={handleExplain} disabled={explainBlocked}>
                  <Cpu size={11} />
                  {td('documentViewer.actions.runExplain')}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </div>

          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="outline" size="sm" className="h-7 gap-1.5 text-[11px]">
                <FolderOpen size={11} className="text-primary" />
                {td('documentViewer.actions.loadQuery')}
                <ChevronDown size={10} className="text-muted-foreground" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="min-w-[200px]" data-testid="load-query-dropdown">
              {savedQueries.length === 0 ? (
                <DropdownMenuItem disabled>{td('documentViewer.empty.noSavedQueries')}</DropdownMenuItem>
              ) : (
                savedQueries.map((sq) => (
                  <DropdownMenuItem
                    key={sq.id}
                    className="justify-between"
                    data-testid={`saved-query-${sq.id}`}
                    onSelect={(e) => {
                      e.preventDefault();
                      handleLoadSaved(sq);
                    }}
                  >
                    <span className="flex min-w-0 items-center gap-2">
                      <FolderOpen size={11} className="shrink-0" />{' '}
                      <span className="truncate">{sq.name}</span>
                    </span>
                    <span className="flex shrink-0 items-center gap-0.5">
                      <Button
                        variant="ghost"
                        size="icon"
                        className={cn(
                          'h-6 w-6',
                          isQueryFavorited(sq) ? 'text-rose-500 hover:text-rose-500' : 'text-muted-foreground',
                        )}
                        onClick={(e) => {
                          e.stopPropagation();
                          handleToggleQueryFavorite(sq);
                        }}
                        data-testid={`favorite-saved-${sq.id}`}
                        title={isQueryFavorited(sq) ? td('documentViewer.tooltips.removeFromFavorites') : td('documentViewer.tooltips.addToFavorites')}
                      >
                        <Heart size={11} className={isQueryFavorited(sq) ? 'fill-current' : ''} />
                      </Button>
                      <Button
                        variant="ghost"
                        size="icon"
                        className="h-6 w-6 text-destructive hover:text-destructive"
                        onClick={(e) => {
                          e.stopPropagation();
                          handleDeleteSaved(sq.id);
                        }}
                        data-testid={`delete-saved-${sq.id}`}
                        title={td('documentViewer.tooltips.deleteSavedQuery')}
                      >
                        <Trash2 size={11} />
                      </Button>
                    </span>
                  </DropdownMenuItem>
                ))
              )}
            </DropdownMenuContent>
          </DropdownMenu>

          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="outline" size="sm" className="h-7 gap-1.5 text-[11px]">
                <Save size={11} className="text-primary" />
                {td('documentViewer.actions.saveQuery')}
                <ChevronDown size={10} className="text-muted-foreground" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="min-w-[150px]">
              <DropdownMenuItem onClick={() => void handleSaveQuery(false)} data-testid="save-query-item">
                <Save size={11} />
                {td('documentViewer.actions.saveAsNew')}
              </DropdownMenuItem>
              <DropdownMenuItem
                onClick={() => void handleSaveQuery(true)}
                data-testid="save-favorite-query-item"
              >
                <Heart size={11} />
                {td('documentViewer.actions.saveAndFavorite')}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>

          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="outline" size="sm" className="h-7 gap-1.5 text-[11px]" data-testid="history-btn">
                <History size={11} className="text-warning" />
                {td('documentViewer.actions.queryHistory')}
                <ChevronDown size={10} className="text-muted-foreground" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="min-w-[260px]" data-testid="history-dropdown">
              {queryHistory.length === 0 ? (
                <DropdownMenuItem disabled>{td('documentViewer.empty.noHistory')}</DropdownMenuItem>
              ) : (
                queryHistory.map((h, i) => (
                  <DropdownMenuItem
                    key={i}
                    data-testid={`history-item-${i}`}
                    onClick={() => handleApplyHistory(h)}
                  >
                    <History size={11} />
                    <span className="truncate">
                      {h.query.queryType === 'aggregate'
                        ? td('documentViewer.history.aggregateSummary', { count: (h.query.pipeline ?? []).length })
                        : td('documentViewer.history.findSummary', { filter: JSON.stringify(h.query.filter ?? {}) })}
                      {h.query.collation && ` · ${collationSummary(h.query.collation)}`}
                    </span>
                  </DropdownMenuItem>
                ))
              )}
            </DropdownMenuContent>
          </DropdownMenu>

          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="outline" size="sm" className="h-7 gap-1.5 text-[11px]">
                <Anchor size={11} className="text-chart-4" />
                {td('documentViewer.actions.setDefaultQuery')}
                <ChevronDown size={10} className="text-muted-foreground" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="min-w-[200px]">
              <DropdownMenuItem onClick={handleSetDefault} data-testid="set-default-item">
                <Check size={11} />
                {td('documentViewer.actions.pinAsDefault')}
              </DropdownMenuItem>
              <DropdownMenuItem onClick={handleClearDefault} data-testid="clear-default-item">
                <Trash2 size={11} />
                {td('documentViewer.actions.clearDefault')}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>

          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="outline" size="sm" className="h-7 gap-1.5 text-[11px]">
                <ExternalLink size={11} className="text-muted-foreground" />
                {td('documentViewer.actions.openQueryIn')}
                <ChevronDown size={10} className="text-muted-foreground" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="min-w-[180px]">
              <DropdownMenuItem
                disabled={!onOpenShell}
                onClick={() => {
                  const shellCommand = buildShellCommand();
                  onOpenShell?.(shellCommand);
                  notify('toast.openedInMongosh', 'info');
                }}
              >
                <ExternalLink size={11} />
                {td('documentViewer.actions.openInMongosh')}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>

        <div className="flex items-center gap-1.5">
          {onOpenExport && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={onOpenExport}
              className="h-7 gap-1.5 text-[11px]"
              data-testid="export-btn"
              title={td('documentViewer.tooltips.openExportWorkspace')}
            >
              <Download size={11} />
              {td('documentViewer.actions.export')}
            </Button>
          )}
          {onImport && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={onImport}
              className="h-7 gap-1.5 text-[11px]"
              data-testid="import-btn"
              title={td('documentViewer.tooltips.importDocuments')}
            >
              <Upload size={11} />
              {td('documentViewer.actions.import')}
            </Button>
          )}
          <Button
            variant={isAIHelperOpen ? 'secondary' : 'outline'}
            size="sm"
            onClick={() => {
              const newOpen = !isAIHelperOpen;
              setIsAIHelperOpen(newOpen);
              if (newOpen) setIsQueryBuilderOpen(false);
            }}
            className={cn('h-7 gap-1.5 text-[11px]', isAIHelperOpen && 'border-primary text-primary')}
            data-testid="toggle-ai-helper"
          >
            <Sparkles size={11} className="text-primary" />
            <span className="font-semibold text-primary">{td('documentViewer.actions.aiHelper')}</span>
          </Button>

          <Button
            variant={isQueryBuilderOpen ? 'secondary' : 'outline'}
            size="sm"
            onClick={() => {
              const newOpen = !isQueryBuilderOpen;
              setIsQueryBuilderOpen(newOpen);
              if (newOpen) {
                setIsAIHelperOpen(false);
                const syncedQuery = syncRulesFromQuery(filterQuery);
                const initialRules = syncedQuery.rules.length > 0 ? syncedQuery.rules : [{
                  id: Math.random().toString(36).substr(2, 9),
                  field: fields[0] || '_id',
                  operator: '$eq',
                  value: ''
                }];
                rulesRef.current = initialRules;
                queryMatchTypeRef.current = syncedQuery.matchType;
                setRules(initialRules);
                setQueryMatchType(syncedQuery.matchType);
                setIsQueryEnabled(true);
                const syncedProj = syncProjectionFromQuery(projectionQuery);
                projectionRulesRef.current = syncedProj;
                setProjectionRules(syncedProj);
                setIsProjectionEnabled(true);
                const syncedSort = syncSortFromQuery(sortQuery);
                sortRulesRef.current = syncedSort;
                setSortRules(syncedSort);
                setIsSortEnabled(true);
                wasOpenRef.current = false;
              } else {
                wasOpenRef.current = false;
              }
            }}
            className={cn('h-7 gap-1.5 text-[11px]', isQueryBuilderOpen && 'border-primary text-primary')}
            data-testid="toggle-query-builder"
          >
            <DatabaseZap size={11} className="text-success" />
            {td('documentViewer.actions.visualQueryBuilder')}
          </Button>
        </div>
      </div>

      {/* 3. Main Workspace Split Area */}
      <ResizablePanelGroup
        id={workspaceGroupId}
        orientation="horizontal"
        defaultLayout={safeSavedLayout ?? workspaceDefaultLayout}
        onLayoutChanged={saveWorkspaceLayout}
        className="min-h-0 min-w-0 flex-1"
      >
        <ResizablePanel id="document-main" minSize="30%" className="flex min-h-0 flex-col">
        <div className="flex h-full min-h-0 min-w-0 flex-col">
            <div className="shrink-0">
            <div className="flex gap-0.5 border-b border-border bg-muted/20 px-3.5 pt-1.5">
              <button
                type="button"
                onClick={() => setQueryMode('find')}
                className={cn(
                  'border-b-2 px-3 py-1.5 text-[11.5px] font-semibold transition-colors',
                  queryMode === 'find' ? 'border-primary text-foreground' : 'border-transparent text-muted-foreground hover:text-foreground'
                )}
              >
                {td('documentViewer.tabs.find')}
              </button>
              <button
                type="button"
                data-testid="mode-aggregate-tab"
                disabled={aggregateBlocked}
                title={aggregateBlocked ? td('common:notOnServer') : undefined}
                onClick={() => setQueryMode('aggregate')}
                className={cn(
                  'border-b-2 px-3 py-1.5 text-[11.5px] font-semibold transition-colors',
                  queryMode === 'aggregate' ? 'border-primary text-foreground' : 'border-transparent text-muted-foreground hover:text-foreground'
                )}
              >
                {td('documentViewer.tabs.aggregation')}
              </button>
              <div className="mb-1 ml-auto self-center">
                <CollationControl value={collation} onChange={setCollation} blocked={collationBlocked} />
              </div>
            </div>

          {queryMode === 'find' ? (
            <div className="shrink-0">
              <FindQueryBar
                shellSyntax
                collapsibleOptions
                optionsOpen={optionsOpen}
                onOptionsOpenChange={setOptionsOpen}
                filter={filterQuery}
                projection={projectionQuery}
                sort={sortQuery}
                onFilterChange={(v) => {
                  setFilterQuery(v);
                  if (isQueryBuilderOpen) syncFilterRulesFromInput(v);
                }}
                onProjectionChange={(v) => {
                  setProjectionQuery(v);
                  if (isQueryBuilderOpen) syncProjectionRulesFromInput(v);
                }}
                onSortChange={(v) => {
                  setSortQuery(v);
                  if (isQueryBuilderOpen) syncSortRulesFromInput(v);
                }}
                filterInvalid={!isFilterValid}
                filterError={filterError}
                filterNotice={filterNotice}
                projectionInvalid={!isProjectionValid}
                sortInvalid={!isSortValid}
                fields={fields}
                schema={schema}
                onRun={handleRun}
                onClearFilter={() => handleClearField('filter')}
                onClearProjection={() => handleClearField('projection')}
                onClearSort={() => handleClearField('sort')}
                skip={skip}
                limit={limit}
                onSkipChange={setSkip}
                onLimitChange={setLimit}
              />
            </div>
          ) : (
          <div className="shrink-0" data-testid="aggregation-pipeline-editor">
            <div className="flex max-h-[min(380px,42vh)] flex-col overflow-hidden border-b border-border bg-muted/20">
              <header className="flex shrink-0 items-center gap-2 border-b border-border px-3 py-2">
                <Badge variant="outline" className="font-mono text-[10px]">
                  {td('documentViewer.pipeline.stageCount', { count: stages.length })}
                </Badge>
                <Button variant="outline" size="sm" onClick={addStage} className="h-7 gap-1 text-[11px]">
                  <Plus size={11} />
                  {td('documentViewer.actions.addStage')}
                </Button>
                <Button variant="ghost" size="icon" className="h-7 w-7" onClick={undoStages} disabled={stagesPast.current.length === 0} aria-label={td('documentViewer.tooltips.undoPipelineChange')} title={td('documentViewer.tooltips.undoPipelineChange')}>
                  <Undo2 size={11} />
                </Button>
                <Button variant="ghost" size="icon" className="h-7 w-7" onClick={redoStages} disabled={stagesFuture.current.length === 0} aria-label={td('documentViewer.tooltips.redoPipelineChange')} title={td('documentViewer.tooltips.redoPipelineChange')}>
                  <Redo2 size={11} />
                </Button>
                <div className="flex-grow" />
              </header>

            <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain">
              <div className="flex flex-col gap-0 p-3 [&>*]:shrink-0">
                {stages.map((stage, index) => {
                  const isValid = isValidStageBody(stage.content);
                  return (
                    // Keyed by position, NOT stage.id: with id keys a reorder makes
                    // React move the mounted Monaco editor's DOM subtree, which
                    // crashes Monaco's scheduled renders ("this.domNode.domNode").
                    // With index keys a reorder is just a value-prop update.
                    <React.Fragment key={index}>
                      <div
                        className={cn(
                          'overflow-hidden rounded-md border border-border bg-background transition-colors',
                          !isValid && 'border-destructive ring-1 ring-destructive',
                          stage.disabled && 'is-disabled opacity-55',
                          'focus-within:border-primary focus-within:ring-1 focus-within:ring-primary'
                        )}
                        data-testid={`pipeline-stage-${index}`}
                        onDragOver={(e) => {
                          if (dragStageIndex === null) return;
                          e.preventDefault();
                          e.dataTransfer.dropEffect = 'move';
                        }}
                        onDrop={(e) => { e.preventDefault(); dropStageAt(index); }}
                      >
                        <div
                          className="flex cursor-grab items-center gap-1.5 border-b border-border bg-muted/30 px-2 py-1.5 active:cursor-grabbing"
                          draggable
                          onDragStart={(e) => {
                            e.dataTransfer.setData('text/plain', String(index));
                            e.dataTransfer.effectAllowed = 'move';
                            setDragStageIndex(index);
                          }}
                          onDragEnd={() => setDragStageIndex(null)}
                        >
                          <GripVertical size={11} className="shrink-0 text-muted-foreground" aria-hidden="true" />
                          <Button variant="ghost" size="icon" className="h-6 w-6" onClick={() => toggleStageCollapsed(stage.id)} aria-label={stage.collapsed ? td('documentViewer.tooltips.expandStage', { n: index + 1 }) : td('documentViewer.tooltips.collapseStage', { n: index + 1 })} title={stage.collapsed ? td('documentViewer.tooltips.expandStage', { n: index + 1 }) : td('documentViewer.tooltips.collapseStage', { n: index + 1 })}>
                            {stage.collapsed ? <ChevronRight size={11} /> : <ChevronDown size={11} />}
                          </Button>
                          <span className="inline-flex h-[18px] w-[18px] shrink-0 items-center justify-center rounded bg-accent text-[10px] text-muted-foreground">{index + 1}</span>
                          <Combobox
                            options={stageOperatorOptions}
                            value={stage.operator}
                            onChange={(op) => updateStageOperator(stage.id, op!)}
                            placeholder={stage.operator}
                            searchPlaceholder={td('documentViewer.pipeline.searchStages')}
                            emptyMessage={td('documentViewer.pipeline.noStageMatches')}
                            aria-label={td('documentViewer.pipeline.stageOperator', { n: index + 1 })}
                            // A collapsed stage has no editor to take focus; the trigger keeps it.
                            focusAfterChoose={stage.collapsed ? undefined : () => setStageEditorFocus(f => ({ index, n: f.n + 1 }))}
                            className="w-[340px]"
                            triggerClassName="h-auto border-0 bg-transparent px-1 py-0.5 font-mono text-xs font-semibold text-chart-4 shadow-none hover:bg-accent"
                          />
                          <Button variant="ghost" size="icon" className="h-5 w-5 text-muted-foreground" onClick={() => void openUrl(stageDocsUrl(stage.operator))} title={td('documentViewer.tooltips.stageDocs', { operator: stage.operator })} aria-label={td('documentViewer.tooltips.stageDocs', { operator: stage.operator })}>
                            <HelpCircle size={11} />
                          </Button>
                          <div className="flex-grow" />
                          {onPreviewAggregate && (
                            <Button
                              variant="ghost"
                              size="icon"
                              className={cn('h-6 w-6', stage.id in stagePreviews && 'bg-accent text-primary')}
                              onClick={() => toggleStagePreview(index)}
                              // Only opening is blocked: an open preview can always be closed.
                              disabled={!(stage.id in stagePreviews) && (stage.disabled || WRITE_STAGES.has(stage.operator))}
                              aria-pressed={stage.id in stagePreviews}
                              title={WRITE_STAGES.has(stage.operator) ? td('documentViewer.tooltips.previewWriteStage') : td('documentViewer.tooltips.previewStage', { n: index + 1 })}
                              aria-label={td('documentViewer.tooltips.previewStage', { n: index + 1 })}
                            >
                              <ScanEye size={11} />
                            </Button>
                          )}
                          <Button variant="ghost" size="icon" className="h-6 w-6" onClick={() => runToStage(index)} disabled={loading || stage.disabled} title={td('documentViewer.tooltips.runPipelineToStage', { n: index + 1 })} aria-label={td('documentViewer.tooltips.runPipelineToStage', { n: index + 1 })}>
                            <Play size={11} />
                          </Button>
                          <Button variant="ghost" size="icon" className="h-6 w-6" onClick={() => toggleStageDisabled(stage.id)} title={stage.disabled ? td('documentViewer.tooltips.enableStage', { n: index + 1 }) : td('documentViewer.tooltips.disableStage', { n: index + 1 })} aria-label={stage.disabled ? td('documentViewer.tooltips.enableStage', { n: index + 1 }) : td('documentViewer.tooltips.disableStage', { n: index + 1 })}>
                            {stage.disabled ? <EyeOff size={11} /> : <Eye size={11} />}
                          </Button>
                          <Button variant="ghost" size="icon" className="h-6 w-6" onClick={() => moveStageUp(index)} disabled={index === 0} aria-label={td('documentViewer.tooltips.moveStageUp', { n: index + 1 })}>
                            <ChevronUp size={11} />
                          </Button>
                          <Button variant="ghost" size="icon" className="h-6 w-6" onClick={() => moveStageDown(index)} disabled={index === stages.length - 1} aria-label={td('documentViewer.tooltips.moveStageDown', { n: index + 1 })}>
                            <ChevronDown size={11} />
                          </Button>
                          <Button variant="ghost" size="icon" className="h-6 w-6 text-destructive hover:text-destructive" onClick={() => removeStage(stage.id)} aria-label={td('documentViewer.tooltips.removeStage', { n: index + 1 })}>
                            <Trash2 size={11} />
                          </Button>
                        </div>
                        {stage.operator === '$lookup' && !stage.collapsed && (
                          <div className="grid grid-cols-4 gap-1.5 border-b border-border bg-muted/20 p-2" data-testid={`lookup-form-${index}`}>
                            {(['from', 'localField', 'foreignField', 'as'] as const).map((key) => (
                              <label key={key} className="flex min-w-0 flex-col gap-0.5">
                                <span className="text-[9px] font-bold uppercase tracking-wide text-muted-foreground">{key}</span>
                                <Input
                                  value={lookupFieldValue(stage, key)}
                                  onChange={(e) => updateLookupField(stage.id, key, e.target.value)}
                                  aria-label={`$lookup ${key}`}
                                  className="h-[22px] font-mono text-[11px]"
                                />
                              </label>
                            ))}
                          </div>
                        )}
                        {!stage.collapsed && (
                          <QueryEditor
                            surface="aggStage"
                            shellSyntax
                            stageOperator={stage.operator}
                            focusToken={stageEditorFocus.index === index ? stageEditorFocus.n : 0}
                            onRun={handleRun}
                            value={stage.content}
                            onChange={(v) => updateStageContent(stage.id, v)}
                            fields={fields}
                            schema={schema}
                            height={120}
                          />
                        )}
                        {!stage.collapsed && stagePreviews[stage.id] && (
                          <StagePreviewPanel
                            index={index}
                            preview={stagePreviews[stage.id]}
                            onRefresh={() => void runStagePreview(index)}
                          />
                        )}
                      </div>
                      {index < stages.length - 1 && (
                        <div className="flex justify-center py-0.5 text-muted-foreground">
                          <ChevronDown size={12} />
                        </div>
                      )}
                    </React.Fragment>
                  );
                })}
              </div>
            </div>
            </div>
          </div>
          )}

            </div>

          <DocumentViewerContext.Provider value={documentViewerContextValue}>
            <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
              {children}
            </div>
          </DocumentViewerContext.Provider>

          {error && (
            <div className="flex shrink-0 select-text items-center gap-2 border-t border-border bg-destructive/10 px-3 py-2 font-mono text-ui-xs text-destructive">
              <AlertCircle size={13} className="shrink-0 text-destructive" />
              <span>{error}</span>
            </div>
          )}
        </div>
        </ResizablePanel>

        {isQueryBuilderOpen && (
          <>
            <ResizableHandle withHandle data-testid="query-builder-resizer" />
            <ResizablePanel id="query-builder" minSize="18%" maxSize="50%" className="flex min-h-0 flex-col">
            <div className="flex h-full min-h-0 w-full flex-col border-l border-border bg-card" data-testid="query-builder-panel">
            <div className="flex shrink-0 items-center justify-between border-b border-border px-3 py-2">
              <div className="flex items-center gap-1.5 text-[11px] font-semibold text-foreground">
                <DatabaseZap size={11} className="text-success" />
                <span>{td('documentViewer.actions.visualQueryBuilder')}</span>
              </div>
              <div className="flex items-center gap-2">
                {(rules.length > 0 || projectionRules.length > 0 || sortRules.length > 0) && (
                  <button
                    onClick={() => {
                      clearAllRules();
                      clearAllProjectionRules();
                      clearAllSortRules();
                    }}
                    className="text-[10px] text-muted-foreground transition-colors hover:text-destructive"
                  >
                    {td('documentViewer.actions.clearAll')}
                  </button>
                )}
                <Button variant="ghost" size="icon" className="h-6 w-6" onClick={() => setIsQueryBuilderOpen(false)} title={td('documentViewer.tooltips.closePanel')}>
                  <X size={12} />
                </Button>
              </div>
            </div>

            <ScrollArea className="min-h-0 flex-1">
            <div className="flex flex-col gap-2 p-3">

              {/* Card 1: Query (Filter) */}
              <div className="rounded-md border border-border bg-background" data-testid="query-card">
                <div className="flex items-center justify-between border-b border-border px-2 py-2">
                  <label className="flex cursor-pointer items-center gap-1.5 text-[11px] font-semibold">
                    <input
                      type="checkbox"
                      checked={isQueryEnabled}
                      onChange={() => handleToggleQueryEnabled(!isQueryEnabled)}
                      className="h-3.5 w-3.5 rounded border-border accent-primary"
                      data-testid="query-enable-checkbox"
                    />
                    <span>{td('documentViewer.builder.query')}</span>
                  </label>
                  {isQueryEnabled && rules.length > 0 && (
                    <select
                      value={queryMatchType}
                      onChange={(e) => updateQueryMatchType(e.target.value as 'and' | 'or')}
                      className="h-7 max-w-[130px] rounded-md border border-border bg-background px-1 text-[10px]"
                      data-testid="query-match-type"
                    >
                      <option value="and">{td('documentViewer.builder.matchAll', { op: '$and' })}</option>
                      <option value="or">{td('documentViewer.builder.matchAny', { op: '$or' })}</option>
                    </select>
                  )}
                </div>
                {isQueryEnabled && (
                  <div className="p-2">
                    {rules.length === 0 ? (
                      <div
                        onClick={addRule}
                        className="cursor-pointer rounded-md border border-dashed border-border px-3 py-4 text-center text-[11px] text-muted-foreground transition-colors hover:border-primary hover:text-foreground"
                        data-testid="query-dropzone"
                      >
                        <span>{td('documentViewer.builder.clickToAddQueryRules')}</span>
                      </div>
                    ) : (
                      <div className="flex flex-col gap-2">
                        {rules.map((rule) => {
                          const isCustomField = rule.field === '__custom__' || !fields.includes(rule.field);
                          return (
                            <div key={rule.id} className="flex items-center gap-1.5 rounded-md border border-border bg-muted/20 p-1.5" data-testid={`query-rule-${rule.id}`}>
                              {/* Field selector */}
                              {isCustomField ? (
                                <div className="flex items-center gap-1 flex-1 min-w-0">
                                  <input 
                                    type="text"
                                    value={rule.field === '__custom__' ? '' : rule.field}
                                    onChange={(e) => updateRule(rule.id, { field: e.target.value })}
                                    placeholder={td('documentViewer.builder.fieldPathPlaceholder')}
                                    className="h-7 min-w-0 flex-1 font-mono text-[11px]"
                                    data-testid={`rule-field-custom-${rule.id}`}
                                  />
                                  {fields.length > 0 && (
                                    <button
                                      onClick={() => updateRule(rule.id, { field: fields[0] })}
                                      className="shrink-0 text-[10px] text-primary hover:underline"
                                    >
                                      {td('documentViewer.actions.listShortcut')}
                                    </button>
                                  )}
                                </div>
                              ) : (
                                <select
                                  value={rule.field}
                                  onChange={(e) => updateRule(rule.id, { field: e.target.value })}
                                  className="h-7 min-w-0 flex-1 rounded-md border border-border bg-background px-2 text-[11px]"
                                  data-testid={`rule-field-${rule.id}`}
                                >
                                  {fields.map(f => (
                                    <option key={f} value={f}>{f}</option>
                                  ))}
                                  <option value="__custom__">{td('documentViewer.builder.customField')}</option>
                                </select>
                              )}

                              {/* Operator selector */}
                              <select
                                value={rule.operator}
                                onChange={(e) => updateRule(rule.id, { operator: e.target.value })}
                                className="h-7 w-[65px] shrink-0 rounded-md border border-border bg-background px-2 text-[11px]"
                                data-testid={`rule-operator-${rule.id}`}
                              >
                                {OPERATORS.map(op => (
                                  <option key={op.value} value={op.value}>{op.labelKey ? td(op.labelKey) : op.label}</option>
                                ))}
                              </select>

                              {/* Value input */}
                              {rule.operator === '$exists' ? (
                                <select
                                  value={rule.value}
                                  onChange={(e) => updateRule(rule.id, { value: e.target.value })}
                                  className="h-7 w-[65px] shrink-0 rounded-md border border-border bg-background px-2 text-[11px]"
                                  data-testid={`rule-value-exists-${rule.id}`}
                                >
                                  <option value="true">true</option>
                                  <option value="false">false</option>
                                </select>
                              ) : (
                                <>
                                  {rule.kind === 'date' ? (
                                    <input
                                      type="datetime-local"
                                      step="0.001"
                                      value={rule.value}
                                      onChange={(e) => updateRule(rule.id, { value: e.target.value })}
                                      className="h-7 min-w-0 flex-1 font-mono text-[11px]"
                                      data-testid={`rule-date-${rule.id}`}
                                    />
                                  ) : (
                                    <input
                                      type="text"
                                      value={rule.value}
                                      onChange={(e) => updateRule(rule.id, { value: e.target.value })}
                                      placeholder={td('documentViewer.builder.valuePlaceholder')}
                                      className="h-7 min-w-0 flex-1 font-mono text-[11px]"
                                      data-testid={`rule-value-${rule.id}`}
                                    />
                                  )}
                                  {DATE_OPERATORS.has(rule.operator) && (
                                    <button
                                      type="button"
                                      onClick={() => updateRule(rule.id, { kind: rule.kind === 'date' ? undefined : 'date', value: '' })}
                                      className={cn(
                                        'shrink-0 rounded p-1 transition-colors hover:bg-accent',
                                        rule.kind === 'date' ? 'text-primary' : 'text-muted-foreground hover:text-foreground'
                                      )}
                                      aria-label={td('documentViewer.builder.dateValue')}
                                      aria-pressed={rule.kind === 'date'}
                                      title={td('documentViewer.builder.dateValue')}
                                      data-testid={`rule-date-toggle-${rule.id}`}
                                    >
                                      <CalendarDays size={11} />
                                    </button>
                                  )}
                                </>
                              )}

                              {/* Delete button */}
                              <button
                                onClick={() => deleteRule(rule.id)}
                                className="p-1 rounded text-muted-foreground transition-colors hover:bg-accent hover:text-destructive"
                                title={td('documentViewer.tooltips.removeRule')}
                              >
                                <Trash2 size={11} />
                              </button>
                            </div>
                          );
                        })}
                        <Button variant="outline" size="sm" onClick={addRule} className="h-7 w-full gap-1 text-[11px]" data-testid="query-add-rule-btn">
                          <Plus size={11} />
                          <span>{td('documentViewer.actions.addRule')}</span>
                        </Button>
                      </div>
                    )}
                  </div>
                )}
              </div>

              {/* Card 2: Projection */}
              <div className="rounded-md border border-border bg-background" data-testid="projection-card">
                <div className="flex items-center justify-between border-b border-border px-2 py-2">
                  <label className="flex cursor-pointer items-center gap-1.5 text-[11px] font-semibold">
                    <input
                      type="checkbox"
                      checked={isProjectionEnabled}
                      onChange={() => handleToggleProjectionEnabled(!isProjectionEnabled)}
                      className="h-3.5 w-3.5 rounded border-border accent-primary"
                      data-testid="projection-enable-checkbox"
                    />
                    <span>{td('documentViewer.builder.projection')}</span>
                  </label>
                </div>
                {isProjectionEnabled && (
                  <div className="p-2">
                    {projectionRules.length === 0 ? (
                      <div
                        onClick={addProjectionRule}
                        className="cursor-pointer rounded-md border border-dashed border-border px-3 py-4 text-center text-[11px] text-muted-foreground transition-colors hover:border-primary hover:text-foreground"
                        data-testid="projection-dropzone"
                      >
                        <span>{td('documentViewer.builder.clickToAddProjection')}</span>
                      </div>
                    ) : (
                      <div className="flex flex-col gap-2">
                        {projectionRules.map((rule) => {
                          const isCustomField = rule.field === '__custom__' || !fields.includes(rule.field);
                          return (
                            <div key={rule.id} className="flex items-center gap-1.5 rounded-md border border-border bg-muted/20 p-1.5" data-testid={`projection-rule-${rule.id}`}>
                              {/* Field selector */}
                              {isCustomField ? (
                                <div className="flex items-center gap-1 flex-1 min-w-0">
                                  <input
                                    type="text"
                                    value={rule.field === '__custom__' ? '' : rule.field}
                                    onChange={(e) => updateProjectionRule(rule.id, { field: e.target.value })}
                                    placeholder={td('documentViewer.builder.fieldPathPlaceholder')}
                                    className="h-7 min-w-0 flex-1 font-mono text-[11px]"
                                    data-testid={`projection-field-custom-${rule.id}`}
                                  />
                                  {fields.length > 0 && (
                                    <button
                                      onClick={() => updateProjectionRule(rule.id, { field: fields[0] })}
                                      className="shrink-0 text-[10px] text-primary hover:underline"
                                    >
                                      {td('documentViewer.actions.listShortcut')}
                                    </button>
                                  )}
                                </div>
                              ) : (
                                <select
                                  value={rule.field}
                                  onChange={(e) => updateProjectionRule(rule.id, { field: e.target.value })}
                                  className="h-7 min-w-0 flex-1 rounded-md border border-border bg-background px-2 text-[11px]"
                                  data-testid={`projection-field-${rule.id}`}
                                >
                                  {fields.map(f => (
                                    <option key={f} value={f}>{f}</option>
                                  ))}
                                  <option value="__custom__">{td('documentViewer.builder.customField')}</option>
                                </select>
                              )}

                              {/* Inclusion/Exclusion toggle */}
                              <select
                                value={rule.include ? '1' : '0'}
                                onChange={(e) => updateProjectionRule(rule.id, { include: e.target.value === '1' })}
                                className="h-7 w-[100px] shrink-0 rounded-md border border-border bg-background px-2 text-[11px]"
                                data-testid={`projection-include-${rule.id}`}
                              >
                                <option value="1">{td('documentViewer.builder.includeOption', { n: 1 })}</option>
                                <option value="0">{td('documentViewer.builder.excludeOption', { n: 0 })}</option>
                              </select>

                              <div className="flex-grow" />

                              {/* Delete button */}
                              <button
                                onClick={() => deleteProjectionRule(rule.id)}
                                className="p-1 rounded text-muted-foreground transition-colors hover:bg-accent hover:text-destructive"
                                title={td('documentViewer.tooltips.removeRule')}
                              >
                                <Trash2 size={11} />
                              </button>
                            </div>
                          );
                        })}
                        <Button variant="outline" size="sm" onClick={addProjectionRule} className="h-7 w-full gap-1 text-[11px]" data-testid="projection-add-rule-btn">
                          <Plus size={11} />
                          <span>{td('documentViewer.actions.addProjection')}</span>
                        </Button>
                      </div>
                    )}
                  </div>
                )}
              </div>

              {/* Card 3: Sort */}
              <div className="rounded-md border border-border bg-background" data-testid="sort-card">
                <div className="flex items-center justify-between border-b border-border px-2 py-2">
                  <label className="flex cursor-pointer items-center gap-1.5 text-[11px] font-semibold">
                    <input
                      type="checkbox"
                      checked={isSortEnabled}
                      onChange={() => handleToggleSortEnabled(!isSortEnabled)}
                      className="h-3.5 w-3.5 rounded border-border accent-primary"
                      data-testid="sort-enable-checkbox"
                    />
                    <span>{td('documentViewer.builder.sort')}</span>
                  </label>
                </div>
                {isSortEnabled && (
                  <div className="p-2">
                    {sortRules.length === 0 ? (
                      <div
                        onClick={addSortRule}
                        className="cursor-pointer rounded-md border border-dashed border-border px-3 py-4 text-center text-[11px] text-muted-foreground transition-colors hover:border-primary hover:text-foreground"
                        data-testid="sort-dropzone"
                      >
                        <span>{td('documentViewer.builder.clickToAddSort')}</span>
                      </div>
                    ) : (
                      <div className="flex flex-col gap-2">
                        {sortRules.map((rule) => {
                          const isCustomField = rule.field === '__custom__' || !fields.includes(rule.field);
                          return (
                            <div key={rule.id} className="flex items-center gap-1.5 rounded-md border border-border bg-muted/20 p-1.5" data-testid={`sort-rule-${rule.id}`}>
                              {/* Field selector */}
                              {isCustomField ? (
                                <div className="flex items-center gap-1 flex-1 min-w-0">
                                  <input
                                    type="text"
                                    value={rule.field === '__custom__' ? '' : rule.field}
                                    onChange={(e) => updateSortRule(rule.id, { field: e.target.value })}
                                    placeholder={td('documentViewer.builder.fieldPathPlaceholder')}
                                    className="h-7 min-w-0 flex-1 font-mono text-[11px]"
                                    data-testid={`sort-field-custom-${rule.id}`}
                                  />
                                  {fields.length > 0 && (
                                    <button
                                      onClick={() => updateSortRule(rule.id, { field: fields[0] })}
                                      className="shrink-0 text-[10px] text-primary hover:underline"
                                    >
                                      {td('documentViewer.actions.listShortcut')}
                                    </button>
                                  )}
                                </div>
                              ) : (
                                <select
                                  value={rule.field}
                                  onChange={(e) => updateSortRule(rule.id, { field: e.target.value })}
                                  className="h-7 min-w-0 flex-1 rounded-md border border-border bg-background px-2 text-[11px]"
                                  data-testid={`sort-field-${rule.id}`}
                                >
                                  {fields.map(f => (
                                    <option key={f} value={f}>{f}</option>
                                  ))}
                                  <option value="__custom__">{td('documentViewer.builder.customField')}</option>
                                </select>
                              )}

                              {/* Direction selector */}
                              <select
                                value={rule.direction}
                                onChange={(e) => updateSortRule(rule.id, { direction: Number(e.target.value) as 1 | -1 })}
                                className="h-7 w-[75px] shrink-0 rounded-md border border-border bg-background px-2 text-[11px]"
                                data-testid={`sort-direction-${rule.id}`}
                              >
                                <option value="1">{td('documentViewer.builder.ascOption', { n: 1 })}</option>
                                <option value="-1">{td('documentViewer.builder.descOption', { n: -1 })}</option>
                              </select>

                              <div className="flex-grow" />

                              {/* Delete button */}
                              <button
                                onClick={() => deleteSortRule(rule.id)}
                                className="p-1 rounded text-muted-foreground transition-colors hover:bg-accent hover:text-destructive"
                                title={td('documentViewer.tooltips.removeRule')}
                              >
                                <Trash2 size={11} />
                              </button>
                            </div>
                          );
                        })}
                        <Button variant="outline" size="sm" onClick={addSortRule} className="h-7 w-full gap-1 text-[11px]" data-testid="sort-add-rule-btn">
                          <Plus size={11} />
                          <span>{td('documentViewer.actions.addSortField')}</span>
                        </Button>
                      </div>
                    )}
                  </div>
                )}
              </div>

            </div>
            </ScrollArea>

            <div className="flex shrink-0 justify-end border-t border-border bg-card p-2">
              <Button onClick={handleRun} disabled={loading || !canRun} size="sm" className="h-7 text-[11px]">
                {td('documentViewer.actions.apply')}
              </Button>
            </div>
            </div>
            </ResizablePanel>
          </>
        )}

        {isAIHelperOpen && (
          <>
            <ResizableHandle withHandle data-testid="ai-helper-resizer" />
            <ResizablePanel id="ai-helper" minSize="18%" maxSize="50%" className="flex min-h-0 flex-col">
              <AIChatPanel
                variant="editor"
                embedded
                connectionId={connectionId}
                connectionName={connectionName}
                scopeKey={storeKey}
                databaseName={databaseName}
                collectionName={collectionName}
                fields={availableFields}
                isOpen={isAIHelperOpen}
                onClose={() => setIsAIHelperOpen(false)}
                onInsertQuery={handleInsertQuery}
                onInsertAndRunQuery={handleInsertAndRunQuery}
                initialMessages={initialChatMessages}
                onMessagesChange={onChatMessagesChange}
                sessionKey={chatSessionKey}
                chatId={aiChatId}
                onChatIdChange={onAIChatIdChange}
              />
            </ResizablePanel>
          </>
        )}
      </ResizablePanelGroup>
    </div>
  );
};
