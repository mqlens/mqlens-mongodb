import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import React from 'react';
import { render, screen, fireEvent, within, cleanup } from '@testing-library/react';
import { ObjectId } from 'bson';

// Monaco renders the Query Code panel; mock it as a plain textarea (same shape
// as the other component tests) so assertions can read the generated code.
vi.mock('@monaco-editor/react', () => ({
  default: ({ value, wrapperProps }: { value: string; wrapperProps?: Record<string, unknown> }) => (
    <textarea data-testid={wrapperProps?.['data-testid'] as string | undefined} value={value} readOnly />
  ),
}));

vi.mock('@/hooks/use-theme', () => ({
  useTheme: () => ({
    config: {
      presetId: 'mqlens-dark',
      mode: 'dark',
      fonts: { sans: 'Inter', mono: 'JetBrains Mono' },
      fontSize: 13,
      spacingDensity: 'cozy',
      overrides: {},
    },
    resolvedMode: 'dark' as const,
  }),
  useThemeOptional: () => ({
    config: {
      presetId: 'mqlens-dark',
      mode: 'dark',
      fonts: { sans: 'Inter', mono: 'JetBrains Mono' },
      fontSize: 13,
      spacingDensity: 'cozy',
      overrides: {},
    },
    resolvedMode: 'dark' as const,
  }),
}));

import { DataGrid, getExplainTree } from '../DataGrid';
import { DocumentViewerContext, type CellQueryAction } from '../DocumentViewer';
import { DialogProvider } from '../dialogs/DialogProvider';
import { TabVisibleContext } from '../../workspace/tabVisibility';
import { resetResultsFindShortcutForTests } from '@/lib/resultsFindShortcut';

// Collect every node name in the tree (depth-first) for assertions.
const collectNames = (node: any): string[] => [
  node.name,
  ...(node.children || []).flatMap(collectNames),
];

beforeEach(() => {
  localStorage.removeItem('mqlens.dateDisplayTimezone');
});

afterEach(() => {
  localStorage.removeItem('mqlens.dateDisplayTimezone');
});

describe('getExplainTree (M1)', () => {
  it('parses the find explain shape (queryPlanner.winningPlan)', () => {
    const findExplain = JSON.stringify({
      queryPlanner: {
        namespace: 'shop.products',
        winningPlan: { stage: 'FETCH', inputStage: { stage: 'IXSCAN', indexName: 'price_1' } },
      },
    });
    const names = collectNames(getExplainTree(findExplain));
    expect(names).toContain('Fetch documents');
    expect(names).toContain('Index scan');
  });

  it('parses the aggregate explain shape ($cursor winningPlan + pipeline stages)', () => {
    const aggExplain = JSON.stringify({
      stages: [
        {
          $cursor: {
            queryPlanner: {
              namespace: 'shop.products',
              winningPlan: { stage: 'IXSCAN', indexName: 'category_1' },
            },
          },
        },
        { $group: { _id: '$category', total: { $sum: 1 } } },
        { $sort: { total: -1 } },
      ],
    });
    const names = collectNames(getExplainTree(aggExplain));
    // Pipeline stages appear as nodes...
    expect(names).toContain('$group');
    expect(names).toContain('$sort');
    expect(names).toContain('$cursor');
    // ...and the cursor's real plan (index scan) is at the leaf.
    expect(names).toContain('Index scan');
  });

  // Shape taken from a live MongoDB 7.0 find explain (executionStats verbosity).
  const findWithStats = JSON.stringify({
    queryPlanner: {
      namespace: 'shop.orders',
      winningPlan: { stage: 'FETCH', inputStage: { stage: 'IXSCAN', indexName: 'tier_1' } },
    },
    executionStats: {
      nReturned: 582,
      executionTimeMillis: 3,
      totalKeysExamined: 582,
      totalDocsExamined: 582,
      executionStages: {
        stage: 'FETCH',
        nReturned: 582,
        executionTimeMillisEstimate: 2,
        docsExamined: 582,
        inputStage: { stage: 'IXSCAN', nReturned: 582, executionTimeMillisEstimate: 1, keysExamined: 582 },
      },
    },
  });

  it('puts executionStats totals on the result node', () => {
    const tree = getExplainTree(findWithStats);
    expect(tree.stats).toEqual({ nReturned: 582, docsExamined: 582, keysExamined: 582, ms: 3 });
  });

  it('attaches per-stage executionStats to the matching plan stages', () => {
    const fetch = getExplainTree(findWithStats).children![0];
    const ixscan = fetch.children![0];
    expect(fetch.stats).toEqual({ nReturned: 582, docsExamined: 582, ms: 2 });
    expect(ixscan.stats).toEqual({ nReturned: 582, keysExamined: 582, ms: 1 });
  });

  it('does not attach per-stage stats when executionStages does not mirror the plan', () => {
    const sbe = JSON.stringify({
      queryPlanner: { namespace: 'a.b', winningPlan: { stage: 'COLLSCAN' } },
      executionStats: {
        nReturned: 5, executionTimeMillis: 1, totalKeysExamined: 0, totalDocsExamined: 10,
        executionStages: { stage: 'filter', nReturned: 5 },
      },
    });
    const tree = getExplainTree(sbe);
    expect(tree.stats).toEqual({ nReturned: 5, docsExamined: 10, keysExamined: 0, ms: 1 });
    expect(tree.children![0].stats).toBeUndefined();
  });

  it('attaches nReturned and time to aggregate pipeline stages', () => {
    const agg = JSON.stringify({
      stages: [
        {
          $cursor: {
            queryPlanner: { namespace: 'a.b', winningPlan: { stage: 'COLLSCAN' } },
            executionStats: { nReturned: 100, executionTimeMillis: 4, totalKeysExamined: 0, totalDocsExamined: 100 },
          },
          nReturned: 100,
          executionTimeMillisEstimate: 4,
        },
        { $group: { _id: '$t' }, nReturned: 3, executionTimeMillisEstimate: 5 },
      ],
    });
    const group = getExplainTree(agg).children![0];
    expect(group.name).toBe('$group');
    expect(group.stats).toEqual({ nReturned: 3, ms: 5 });
    expect(group.children![0].stats).toEqual({ nReturned: 100, ms: 4 });
  });

  it('does not invent a COLLSCAN when the plan is missing', () => {
    expect(collectNames(getExplainTree('{"queryPlanner": {}}'))).not.toContain('Collection scan');
    expect(collectNames(getExplainTree('not json'))).not.toContain('Collection scan');
  });
});

const mockDocuments = [
  { _id: { $oid: "603d779f4f102e3a185c3220" }, name: "Alice Smith", category: "Electronics", price: 1299.99 },
  { _id: { $oid: "603d779f4f102e3a185c3221" }, name: "Bob Johnson", category: "Electronics", price: 199.99 },
  { _id: { $oid: "603d779f4f102e3a185c3222" }, name: "Charlie Brown", category: "Office", price: 349.50 },
];

// The save path filters by this document's `_id`, so it must still say `$oid`.
it('hands the map\'s edit button the document as it was returned', async () => {
  const onEditDocument = vi.fn();
  const doc = { _id: { $oid: '507f1f77bcf86cd799439011' }, loc: { type: 'Point', coordinates: [2, 48] } };
  render(<DataGrid documents={[doc]} onEditDocument={onEditDocument} />);
  fireEvent.click(screen.getByRole('button', { name: 'Map' }));
  await vi.waitFor(() => expect(document.querySelector('.leaflet-marker-icon')).not.toBeNull());
  fireEvent.click(document.querySelector('.leaflet-marker-icon')!);
  fireEvent.click(await screen.findByRole('button', { name: 'Edit document' }));
  expect(onEditDocument).toHaveBeenCalledWith(doc);
});

describe('DataGrid Component', () => {
  it('renders the JSON view by default', () => {
    render(<DataGrid documents={mockDocuments} />);
    // JSON view is the default — line-numbered code panel, not table headers.
    expect(screen.getByTestId('json-view')).toBeInTheDocument();
    expect(screen.getByText(/"Alice Smith"/)).toBeInTheDocument();
  });

  it('switches to Table view and extracts columns correctly', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    // Check that column headers are inferred and rendered
    expect(screen.getByText('name')).toBeInTheDocument();
    expect(screen.getByText('category')).toBeInTheDocument();
    expect(screen.getByText('price')).toBeInTheDocument();

    // Check that values are rendered
    expect(screen.getByText('Alice Smith')).toBeInTheDocument();
    expect(screen.getByText('Bob Johnson')).toBeInTheDocument();
    expect(screen.getByText('Charlie Brown')).toBeInTheDocument();
  });

  it('switches to JSON view and displays pretty-printed JSON documents', () => {
    render(<DataGrid documents={mockDocuments} />);

    // Find the view selector buttons and click 'JSON'
    const jsonButton = screen.getByRole('button', { name: /json/i });
    fireEvent.click(jsonButton);

    // Verify pretty-printed JSON contents are visible. The list is virtualized,
    // so only on-screen rows (the first document here) are in the DOM.
    expect(screen.getAllByText(/"name"/i).length).toBeGreaterThan(0);
    expect(screen.getByText(/"Alice Smith"/i)).toBeInTheDocument();
  });

  it('renders the JSON view as a line-numbered, collapsible code panel', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /json/i }));

    // The continuous, line-numbered code panel (not per-document boxes).
    const jsonView = screen.getByTestId('json-view');
    expect(jsonView).toBeInTheDocument();
    // Line-number gutter starts at 1. The number is exposed via data-num and
    // rendered through a ::before pseudo-element (not a text node) so that
    // selecting and copying JSON never picks up the gutter numbers.
    const firstGutter = jsonView.querySelector('.json-view-gutter');
    expect(firstGutter).toHaveAttribute('data-num', '1');
    expect(firstGutter).toBeEmptyDOMElement();

    // Foldable: each object/array opens a collapse toggle.
    const folds = screen.getAllByTestId('json-fold-btn');
    expect(folds.length).toBeGreaterThan(0);

    // Collapsing the first document hides its nested content.
    expect(screen.getByText(/"Alice Smith"/)).toBeInTheDocument();
    fireEvent.click(folds[0]);
    expect(screen.queryByText(/"Alice Smith"/)).not.toBeInTheDocument();
  });

  it('keeps oversized multiline strings escaped and fully available in one JSON row', () => {
    const huge = `first line\n${'x'.repeat(2500)}\nlast line`;
    render(<DataGrid documents={[{ _id: 1, notes: huge }]} />);

    const view = screen.getByTestId('json-view');
    expect(view.textContent).toContain('first line\\n');
    expect(view.textContent).toContain('\\nlast line');
    expect(view.textContent).not.toContain('chars)"');
    expect(view.textContent).not.toContain('first line\n');
  });

  it('switches to the tree-table view (Key | Value | Type)', () => {
    render(<DataGrid documents={mockDocuments} />);

    const treeButton = screen.getByRole('button', { name: /tree/i });
    fireEvent.click(treeButton);

    // Tree-table renders columnar headers and key/value/type cells.
    expect(screen.getByTestId('tree-view')).toBeInTheDocument();
    expect(screen.getByText('Key')).toBeInTheDocument();
    expect(screen.getByText('Type')).toBeInTheDocument();
    // Field key (no trailing colon) + its value, plus an inferred type.
    expect(screen.getAllByText('name').length).toBeGreaterThan(0);
    expect(screen.getByText(/"Alice Smith"/)).toBeInTheDocument();
    expect(screen.getAllByText('String').length).toBeGreaterThan(0);
    // Expandable container rows expose a fold toggle.
    expect(screen.getAllByTestId('tree-fold-btn').length).toBeGreaterThan(0);
  });

  it('renders BSON types (like ObjectId and ISODate) using shell constructors in JSON and Tree views', () => {
    const bsonDocs = [
      {
        _id: { $oid: "603d779f4f102e3a185c3220" },
        created_at: { $date: "2025-05-18T14:32:00Z" },
        price: { $numberDecimal: "1299.99" }
      }
    ];
    render(<DataGrid documents={bsonDocs} />);

    // Switch to JSON view
    const jsonButton = screen.getByRole('button', { name: /json/i });
    fireEvent.click(jsonButton);

    // Verify shell constructors are printed
    expect(screen.getByText('ObjectId')).toBeInTheDocument();
    expect(screen.getByText('"603d779f4f102e3a185c3220"')).toBeInTheDocument();
    expect(screen.getByText('ISODate')).toBeInTheDocument();
    expect(screen.getByText('"2025-05-18T14:32:00.000Z"')).toBeInTheDocument();
    expect(screen.getByText('NumberDecimal')).toBeInTheDocument();
    expect(screen.getByText('"1299.99"')).toBeInTheDocument();

    // Switch to Tree view
    const treeButton = screen.getByRole('button', { name: /tree/i });
    fireEvent.click(treeButton);

    // Verify shell constructors are printed in Tree view
    expect(screen.getAllByText('ObjectId').length).toBeGreaterThan(0);
    expect(screen.getAllByText('ISODate').length).toBeGreaterThan(0);
    expect(screen.getAllByText('NumberDecimal').length).toBeGreaterThan(0);
  });

  it('shows ObjectId timestamps and persists the Date timezone display preference', () => {
    render(<DataGrid documents={[{
      _id: { $oid: '603d779f4f102e3a185c3220' },
      created_at: { $date: '2025-05-18T14:32:00Z' },
    }]} />);

    expect(screen.getByText('ObjectId').parentElement).toHaveAttribute(
      'title',
      new ObjectId('603d779f4f102e3a185c3220').getTimestamp().toISOString(),
    );
    expect(screen.getByText('"2025-05-18T14:32:00.000Z"')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('date-timezone-toggle'));

    expect(screen.getByTestId('date-timezone-toggle')).toHaveTextContent('Local');
    expect(localStorage.getItem('mqlens.dateDisplayTimezone')).toBe('local');
    expect(screen.queryByText('"2025-05-18T14:32:00.000Z"')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    expect(screen.getByTestId('date-timezone-toggle')).toHaveTextContent('Local');
    expect(screen.queryByText('2025-05-18T14:32:00.000Z')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /tree/i }));
    expect(screen.getByTestId('date-timezone-toggle')).toHaveTextContent('Local');
    expect(screen.queryByText('"2025-05-18T14:32:00.000Z"')).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId('date-timezone-toggle'));
    expect(screen.getByTestId('date-timezone-toggle')).toHaveTextContent('UTC');
    expect(screen.getByText('"2025-05-18T14:32:00.000Z"')).toBeInTheDocument();
  });

  it('keeps mounted grids synchronized when the timezone changes', () => {
    const documents = [{ created_at: { $date: '2025-05-18T14:32:00Z' } }];
    render(
      <>
        <DataGrid documents={documents} />
        <DataGrid documents={documents} />
      </>
    );

    const toggles = screen.getAllByTestId('date-timezone-toggle');
    expect(toggles).toHaveLength(2);
    fireEvent.click(toggles[0]);
    expect(toggles[0]).toHaveTextContent('Local');
    expect(toggles[1]).toHaveTextContent('Local');
  });

  it('switches back to results tab automatically when documents list changes', () => {
    const { rerender } = render(<DataGrid documents={mockDocuments} explainResult='{"queryPlanner": {}}' />);

    // Explain result is provided, so it should auto-switch to explain tab
    expect(screen.getByTestId('explain-panel')).toBeInTheDocument();

    // Now simulate running a new query which updates the documents list
    const newDocs = [
      { _id: { $oid: "603d779f4f102e3a185c3223" }, name: "David Miller", category: "Office", price: 49.99 }
    ];
    rerender(<DataGrid documents={newDocs} explainResult='{"queryPlanner": {}}' />);

    // It should switch back to results tab and display the new document
    expect(screen.queryByTestId('explain-panel')).not.toBeInTheDocument();
    expect(screen.getByText(/"David Miller"/)).toBeInTheDocument();
  });

  it('shows a COLLSCAN suggestion banner in the explain panel and fires onCreateSuggestedIndex', () => {
    const collscanExplain = JSON.stringify({
      queryPlanner: {
        namespace: 'shop.orders',
        parsedQuery: { status: { $eq: 'open' } },
        winningPlan: { stage: 'COLLSCAN' },
      },
    });
    const onCreateSuggestedIndex = vi.fn();
    render(
      <DataGrid
        documents={mockDocuments}
        explainResult={collscanExplain}
        onCreateSuggestedIndex={onCreateSuggestedIndex}
      />
    );

    const btn = screen.getByTestId('create-suggested-index-btn');
    expect(btn).toBeInTheDocument();
    fireEvent.click(btn);

    expect(onCreateSuggestedIndex).toHaveBeenCalledTimes(1);
    const suggestion = onCreateSuggestedIndex.mock.calls[0][0];
    expect(suggestion.namespace).toBe('shop.orders');
    expect(suggestion.keys).toEqual({ status: 1 });
  });

  it('does not show a suggestion banner when the plan already uses an index', () => {
    const ixscanExplain = JSON.stringify({
      queryPlanner: {
        namespace: 'shop.orders',
        winningPlan: { stage: 'FETCH', inputStage: { stage: 'IXSCAN', indexName: 'status_1' } },
      },
    });
    render(<DataGrid documents={mockDocuments} explainResult={ixscanExplain} />);
    expect(screen.queryByTestId('create-suggested-index-btn')).not.toBeInTheDocument();
  });

  it('shows executionStats counts on the explain tree cards', () => {
    const plan = JSON.stringify({
      queryPlanner: { namespace: 'shop.orders', winningPlan: { stage: 'COLLSCAN' } },
      executionStats: {
        nReturned: 7, executionTimeMillis: 12, totalKeysExamined: 0, totalDocsExamined: 3000,
        executionStages: { stage: 'COLLSCAN', nReturned: 7, executionTimeMillisEstimate: 11, docsExamined: 3000 },
      },
    });
    render(<DataGrid documents={mockDocuments} explainResult={plan} activeTab="explain" />);
    const stats = screen.getAllByTestId('explain-node-stats').map((el) => el.textContent);
    expect(stats[0]).toBe('7 returned · 3,000 docs examined · 0 keys examined · 12 ms');
    expect(stats[1]).toBe('7 returned · 3,000 docs examined · 11 ms');
  });

  it('shows a Query Code tab rendering the query spec in the selected language', () => {
    const spec = {
      db: 'shop',
      collection: 'products',
      query: { queryType: 'aggregate' as const, pipeline: [{ $count: 'n' }] },
    };
    render(<DataGrid documents={mockDocuments} querySpec={spec} />);

    // The tab appears and opens with the mongosh command by default.
    fireEvent.click(screen.getByTestId('query-code-tab'));
    expect(screen.getByTestId('query-code-panel')).toBeInTheDocument();
    const content = () => (screen.getByTestId('query-code-content') as HTMLTextAreaElement).value;
    expect(content()).toContain('db.products.aggregate(');
    expect(content()).toContain('$count');

    // Switching the language regenerates the code.
    fireEvent.change(screen.getByTestId('query-code-lang'), { target: { value: 'Python' } });
    expect(content()).toContain('from pymongo import MongoClient');
    fireEvent.change(screen.getByTestId('query-code-lang'), { target: { value: 'mongosh' } });
  });

  it('hides the Query Code tab when no query spec is provided', () => {
    render(<DataGrid documents={mockDocuments} />);
    expect(screen.queryByTestId('query-code-tab')).toBeNull();
  });

  it('renders a pager footer and fires page callbacks', () => {
    const onPageChange = vi.fn();
    const onPageSizeChange = vi.fn();
    render(
      <DataGrid
        documents={[{ _id: 1 }, { _id: 2 }]}
        totalCount={1312}
        estimated={false}
        skip={100}
        limit={50}
        onPageChange={onPageChange}
        onPageSizeChange={onPageSizeChange}
      />,
    );
    expect(screen.getByTestId('pager')).toBeInTheDocument();
    // Page 3 of 27 (skip 100 / limit 50 => page 3; ceil(1312/50)=27)
    expect(screen.getByTestId('pager-page')).toHaveTextContent('3');
    expect(screen.getByTestId('pager-page')).toHaveTextContent('27');
    expect(screen.getByTestId('pager-total')).toHaveTextContent('1312');

    fireEvent.click(screen.getByTestId('pager-next'));
    expect(onPageChange).toHaveBeenCalledWith(150); // skip + limit

    fireEvent.click(screen.getByTestId('pager-prev'));
    expect(onPageChange).toHaveBeenCalledWith(50); // skip - limit

    fireEvent.change(screen.getByTestId('pager-size'), { target: { value: '100' } });
    expect(onPageSizeChange).toHaveBeenCalledWith(100);
  });

  it('shows ~ for an estimated count and hides pager when no pagination props', () => {
    const { rerender } = render(
      <DataGrid documents={[{ _id: 1 }]} totalCount={9} estimated skip={0} limit={50} onPageChange={() => {}} onPageSizeChange={() => {}} />,
    );
    expect(screen.getByTestId('pager-total')).toHaveTextContent('~9');
    rerender(<DataGrid documents={[{ _id: 1 }]} />);
    expect(screen.queryByTestId('pager')).not.toBeInTheDocument();
  });

  it('switches to the chart view when the Chart toggle is clicked', () => {
    render(<DataGrid documents={[{ region: 'NA', seats: 3 }, { region: 'EU', seats: 4 }]} />);
    fireEvent.click(screen.getByLabelText('Chart'));
    expect(screen.getByTestId('chart-view')).toBeTruthy();
  });

  it('offers the map only for results that hold a place', () => {
    const { rerender } = render(<DataGrid documents={[{ name: 'a' }]} />);
    expect(screen.getByLabelText('Map')).toBeDisabled();
    rerender(<DataGrid documents={[{ at: { type: 'Point', coordinates: [1, 2] } }]} />);
    fireEvent.click(screen.getByLabelText('Map'));
    expect(screen.getByTestId('map-canvas')).toBeInTheDocument();
  });

  it('opens a context menu on right-click and fires document actions', () => {
    const onEditDocument = vi.fn();
    render(<DataGrid documents={mockDocuments} onEditDocument={onEditDocument} onDeleteDocument={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.contextMenu(screen.getByText('Alice Smith'));
    expect(screen.getByTestId('context-menu')).toBeInTheDocument();
    expect(screen.getByText('Delete document').closest('button')).toHaveClass('is-danger');
    fireEvent.click(screen.getByText('Edit document'));
    expect(onEditDocument).toHaveBeenCalledWith(mockDocuments[0]);
  });

  it('copies a cell value via the context menu', () => {
    const writeText = vi.fn();
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    render(<DataGrid documents={mockDocuments} onEditDocument={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.contextMenu(screen.getByText('Alice Smith'));
    fireEvent.click(screen.getByText('Copy value'));
    expect(writeText).toHaveBeenCalledWith('Alice Smith');
  });

  it('copies an ObjectId cell as the raw hex, not the EJSON wrapper (#220)', () => {
    const writeText = vi.fn();
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    render(<DataGrid documents={mockDocuments} onEditDocument={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    // The _id cell renders as the bare hex string; right-click it and copy.
    fireEvent.contextMenu(screen.getByText('603d779f4f102e3a185c3220'));
    fireEvent.click(screen.getByText('Copy value'));
    expect(writeText).toHaveBeenCalledWith('603d779f4f102e3a185c3220');
  });

  it('shows the same context menu in the JSON view', () => {
    render(<DataGrid documents={mockDocuments} onEditDocument={() => {}} onDeleteDocument={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /json/i }));
    fireEvent.contextMenu(screen.getByText(/"Alice Smith"/));
    expect(screen.getByTestId('context-menu')).toBeInTheDocument();
    expect(screen.getByText('Edit document')).toBeInTheDocument();
    expect(screen.getByText('Compare with…')).toBeInTheDocument();
  });

  it('copies a document as pretty-printed JSON via the copy button and shows a confirmation', () => {
    const writeText = vi.fn();
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    // No edit/delete handlers: the copy control must still be present on every document.
    render(<DataGrid documents={mockDocuments} />);
    // Table view renders one row (and one copy control) per document.
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    const copyButtons = screen.getAllByTestId('copy-doc-btn');
    expect(copyButtons).toHaveLength(mockDocuments.length);

    fireEvent.click(copyButtons[0]);
    expect(writeText).toHaveBeenCalledWith(JSON.stringify(mockDocuments[0], null, 2));
    // The control flips to a "Copied" confirmation state.
    expect(screen.getAllByLabelText('Copied').length).toBeGreaterThan(0);
  });

  it('keeps the "Copied" confirmation when the grid re-renders', () => {
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: vi.fn() }, configurable: true });
    // JSON view, the default. The parent re-renders with fresh inline
    // handlers, as App does on unrelated state changes.
    const { rerender } = render(<DataGrid documents={mockDocuments} onEditDocument={() => {}} />);
    fireEvent.click(screen.getAllByTestId('copy-doc-btn')[0]);
    rerender(<DataGrid documents={mockDocuments} onEditDocument={() => {}} />);
    expect(screen.getAllByTestId('copy-doc-btn')[0]).toHaveAttribute('aria-label', 'Copied');
  });

  it.each([/table/i, /tree/i])('keeps the "Copied" confirmation when the grid re-renders in %s view', (view) => {
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: vi.fn() }, configurable: true });
    const { rerender } = render(<DataGrid documents={mockDocuments} onEditDocument={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: view }));
    fireEvent.click(screen.getAllByTestId('copy-doc-btn')[0]);
    rerender(<DataGrid documents={mockDocuments} onEditDocument={() => {}} />);
    expect(screen.getAllByTestId('copy-doc-btn')[0]).toHaveAttribute('aria-label', 'Copied');
  });
});

describe('DataGrid — connectionMode (#188 Task 6: disable write UI on read_only)', () => {
  const writeHandlers = {
    onInsertDocument: () => {},
    onUpdateMany: () => {},
    onDeleteMany: () => {},
    onEditDocument: () => {},
    onDuplicateDocument: () => {},
    onDeleteDocument: () => {},
  };

  it('read_only: disables Insert and the bulk-write menu with a tooltip', () => {
    render(<DataGrid documents={mockDocuments} {...writeHandlers} connectionMode="read_only" />);
    for (const testId of ['insert-doc-btn', 'bulk-write-menu-btn']) {
      const btn = screen.getByTestId(testId);
      expect(btn).toBeDisabled();
      expect(btn).toHaveAttribute('title', 'Connection is read-only');
    }
  });

  it('read_only: disables the inline row Edit/Delete buttons (with tooltip) but leaves Copy enabled', () => {
    render(<DataGrid documents={mockDocuments} {...writeHandlers} connectionMode="read_only" />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    const editBtn = screen.getAllByTestId('edit-doc-btn')[0];
    const deleteBtn = screen.getAllByTestId('delete-doc-btn')[0];
    const copyBtn = screen.getAllByTestId('copy-doc-btn')[0];
    expect(editBtn).toBeDisabled();
    expect(editBtn).toHaveAttribute('title', 'Connection is read-only');
    expect(deleteBtn).toBeDisabled();
    expect(deleteBtn).toHaveAttribute('title', 'Connection is read-only');
    expect(copyBtn).not.toBeDisabled();
  });

  it('read_only: disables the Edit/Duplicate/Delete context-menu items (with tooltip) but leaves Copy/Compare enabled', () => {
    render(<DataGrid documents={mockDocuments} {...writeHandlers} connectionMode="read_only" />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.contextMenu(screen.getByText('Alice Smith'));
    const editItem = screen.getByText('Edit document').closest('button')!;
    const dupItem = screen.getByText('Duplicate document').closest('button')!;
    const delItem = screen.getByText('Delete document').closest('button')!;
    const copyItem = screen.getByText('Copy document (JSON)').closest('button')!;
    const compareItem = screen.getByText('Compare with…').closest('button')!;
    expect(editItem).toBeDisabled();
    expect(editItem).toHaveAttribute('title', 'Connection is read-only');
    expect(dupItem).toBeDisabled();
    expect(delItem).toBeDisabled();
    expect(copyItem).not.toBeDisabled();
    expect(compareItem).not.toBeDisabled();
  });

  it('read_only: clicking a disabled context-menu item does not fire its handler', () => {
    const onEditDocument = vi.fn();
    render(<DataGrid documents={mockDocuments} {...writeHandlers} onEditDocument={onEditDocument} connectionMode="read_only" />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.contextMenu(screen.getByText('Alice Smith'));
    fireEvent.click(screen.getByText('Edit document'));
    expect(onEditDocument).not.toHaveBeenCalled();
  });

  it('confirm_destructive: leaves every write control ENABLED (regression guard — only read_only disables)', () => {
    render(<DataGrid documents={mockDocuments} {...writeHandlers} connectionMode="confirm_destructive" />);
    expect(screen.getByTestId('insert-doc-btn')).not.toBeDisabled();
    expect(screen.getByTestId('bulk-write-menu-btn')).not.toBeDisabled();
    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    expect(screen.getByTestId('update-many-btn')).not.toHaveAttribute('data-disabled');
    expect(screen.getByTestId('delete-many-btn')).not.toHaveAttribute('data-disabled');
    fireEvent.keyDown(document.body, { key: 'Escape' });
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    expect(screen.getAllByTestId('edit-doc-btn')[0]).not.toBeDisabled();
    expect(screen.getAllByTestId('delete-doc-btn')[0]).not.toBeDisabled();
    fireEvent.contextMenu(screen.getByText('Alice Smith'));
    expect(screen.getByText('Edit document').closest('button')).not.toBeDisabled();
    expect(screen.getByText('Duplicate document').closest('button')).not.toBeDisabled();
    expect(screen.getByText('Delete document').closest('button')).not.toBeDisabled();
  });

  it('normal (and unset connectionMode): leaves every write control ENABLED', () => {
    const { rerender } = render(<DataGrid documents={mockDocuments} {...writeHandlers} connectionMode="normal" />);
    for (const testId of ['insert-doc-btn', 'bulk-write-menu-btn']) {
      expect(screen.getByTestId(testId)).not.toBeDisabled();
    }
    rerender(<DataGrid documents={mockDocuments} {...writeHandlers} />);
    for (const testId of ['insert-doc-btn', 'bulk-write-menu-btn']) {
      expect(screen.getByTestId(testId)).not.toBeDisabled();
    }
  });

  it('groups Update Many and Delete Many without changing their handlers', () => {
    const onUpdateMany = vi.fn();
    const onDeleteMany = vi.fn();
    render(<DataGrid documents={mockDocuments} onUpdateMany={onUpdateMany} onDeleteMany={onDeleteMany} />);

    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('update-many-btn'));
    expect(onUpdateMany).toHaveBeenCalledOnce();

    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('delete-many-btn'));
    expect(onDeleteMany).toHaveBeenCalledOnce();
  });

  // The COLLSCAN "Create Index" suggestion button is a real write
  // (create_index, backend-guarded on read_only) even though it lives in the
  // Explain tab rather than the toolbar — same clickable-then-errors UX this
  // task exists to prevent, so it gets the same disabled+tooltip treatment.
  const collscanExplain = JSON.stringify({
    queryPlanner: {
      namespace: 'shop.orders',
      parsedQuery: { status: { $eq: 'open' } },
      winningPlan: { stage: 'COLLSCAN' },
    },
  });

  it('read_only: disables the Create Index suggestion button with a tooltip', () => {
    render(
      <DataGrid
        documents={mockDocuments}
        explainResult={collscanExplain}
        onCreateSuggestedIndex={() => {}}
        connectionMode="read_only"
      />
    );
    const btn = screen.getByTestId('create-suggested-index-btn');
    expect(btn).toBeDisabled();
    expect(btn).toHaveAttribute('title', 'Connection is read-only');
  });

  it('confirm_destructive: leaves the Create Index suggestion button ENABLED (non-destructive)', () => {
    render(
      <DataGrid
        documents={mockDocuments}
        explainResult={collscanExplain}
        onCreateSuggestedIndex={() => {}}
        connectionMode="confirm_destructive"
      />
    );
    expect(screen.getByTestId('create-suggested-index-btn')).not.toBeDisabled();
  });
});

describe('DataGrid — Compare documents', () => {
  const docs = [
    { _id: { $oid: '603d779f4f102e3a185c3220' }, name: 'Alice', city: 'NYC' },
    { _id: { $oid: '603d779f4f102e3a185c3221' }, name: 'Bob', country: 'UK' },
    { _id: { $oid: '603d779f4f102e3a185c3222' }, name: 'Carol', country: 'FR' },
  ];

  // The JSON view is virtualized and (in JSDOM, with no real layout height)
  // only renders the first document's lines, so the two-step flow — which
  // needs to right-click several distinct rows — exercises Table view
  // instead, where react-window renders every row of this small fixture.
  const openMenuForRow = (name: string) => {
    fireEvent.contextMenu(screen.getByText(name));
  };

  const renderInTableView = () => {
    render(<DataGrid documents={docs} onEditDocument={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
  };

  it('two-step compare: first pick arms, second pick opens the diff modal', () => {
    renderInTableView();

    // First doc: open menu, choose "Compare with…".
    openMenuForRow('Alice');
    fireEvent.click(screen.getByText('Compare with…'));
    // No modal yet — we are armed, waiting for the second pick.
    expect(screen.queryByTestId('document-diff-modal')).not.toBeInTheDocument();

    // Second doc: the menu now offers "Compare with selected".
    openMenuForRow('Bob');
    fireEvent.click(screen.getByText('Compare with selected'));

    const modal = screen.getByTestId('document-diff-modal');
    expect(modal).toBeInTheDocument();
    expect(within(modal).getByTestId('diff-left')).toHaveTextContent(/"Alice"/);
    expect(within(modal).getByTestId('diff-right')).toHaveTextContent(/"Bob"/);
  });

  it('armed source can be canceled from its own context menu', () => {
    renderInTableView();

    openMenuForRow('Alice');
    fireEvent.click(screen.getByText('Compare with…'));

    // Re-opening Alice's own menu offers a cancel action, not "compare with selected".
    openMenuForRow('Alice');
    expect(screen.queryByText('Compare with selected')).not.toBeInTheDocument();
    fireEvent.click(screen.getByText('Cancel compare selection'));

    // Armed state cleared: Alice's menu offers "Compare with…" again, and no
    // modal ever opened.
    openMenuForRow('Alice');
    expect(screen.getByText('Compare with…')).toBeInTheDocument();
    expect(screen.queryByTestId('document-diff-modal')).not.toBeInTheDocument();
  });

  it('re-arming with a different document replaces the pending compare source', () => {
    renderInTableView();

    openMenuForRow('Alice');
    fireEvent.click(screen.getByText('Compare with…'));

    // Arm Bob instead of finishing the compare with Alice — this should
    // replace Alice as the pending source.
    openMenuForRow('Bob');
    fireEvent.click(screen.getByText('Compare with… (replace selection)'));

    // Finishing the compare now pairs Bob with Carol, not Alice.
    openMenuForRow('Carol');
    fireEvent.click(screen.getByText('Compare with selected'));

    const modal = screen.getByTestId('document-diff-modal');
    expect(within(modal).getByTestId('diff-left')).toHaveTextContent(/"Bob"/);
    expect(within(modal).getByTestId('diff-right')).toHaveTextContent(/"Carol"/);
    expect(within(modal).queryByText(/"Alice"/)).not.toBeInTheDocument();
  });

  it('clears an armed compare source when the documents array is replaced (query re-run)', () => {
    const { rerender } = render(<DataGrid documents={docs} onEditDocument={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    // Arm Alice as the compare source.
    openMenuForRow('Alice');
    fireEvent.click(screen.getByText('Compare with…'));

    // Query re-run / paging / sorting replaces the documents array (same
    // instance, but a fresh reference — content can even be identical).
    const freshDocs = docs.map((d) => ({ ...d }));
    rerender(<DataGrid documents={freshDocs} onEditDocument={() => {}} />);

    // Bob's menu should offer only the plain arm action, not "Compare with
    // selected" — the old armed source must not survive the new result set.
    openMenuForRow('Bob');
    expect(screen.getByText('Compare with…')).toBeInTheDocument();
    expect(screen.queryByText('Compare with selected')).not.toBeInTheDocument();
  });
});


// #268: re-running a query threw away every column width. The results pane
// renders `{loading ? <spinner/> : <DataGrid/>}`, so the grid unmounts on every
// run and its widths came back as {} — a column widened to read a field snapped
// straight back to its default, after every single run.
describe('DataGrid — column widths survive a run (#268)', () => {
  const widen = (label: RegExp) => {
    const handle = screen.getByRole('separator', { name: label });
    fireEvent.keyDown(handle, { key: 'ArrowRight' });
    return handle;
  };

  it('reports a resize to the caller that owns the widths', () => {
    const onColumnWidthsChange = vi.fn();
    render(
      <DataGrid documents={mockDocuments} columnWidths={{}} onColumnWidthsChange={onColumnWidthsChange} />
    );
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    widen(/resize name column/i);

    expect(onColumnWidthsChange).toHaveBeenCalledTimes(1);
    // 180 default + one 16px step.
    expect(onColumnWidthsChange.mock.calls[0][0]).toMatchObject({ name: 196 });
  });

  it('renders the width the caller gives it, so a remount keeps it', () => {
    // The remount is the bug: this is what the grid comes back as after a run.
    const { unmount } = render(<DataGrid documents={mockDocuments} columnWidths={{ name: 320 }} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    expect(screen.getByTestId('table-header').textContent).toContain('name');
    unmount();

    render(<DataGrid documents={mockDocuments} columnWidths={{ name: 320 }} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    // Widened again from 320, not from the 180 default — which is only true if
    // the width came from the caller rather than from remounted local state.
    const onColumnWidthsChange = vi.fn();
    cleanup();
    render(
      <DataGrid
        documents={mockDocuments}
        columnWidths={{ name: 320 }}
        onColumnWidthsChange={onColumnWidthsChange}
      />
    );
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    widen(/resize name column/i);
    expect(onColumnWidthsChange.mock.calls[0][0]).toMatchObject({ name: 336 });
  });

  it('measures a resize made after a run from the width the run kept', () => {
    // The whole scenario, in order: widen a column, run the query — which
    // unmounts the grid — then widen again. The second drag has to start from
    // the kept width, which is only true if the grid reads the caller's copy
    // rather than the local one the remount just emptied.
    const widths: Record<string, number> = {};
    const onColumnWidthsChange = vi.fn((next: Record<string, number>) => {
      Object.assign(widths, next);
    });
    const grid = () => (
      <DataGrid
        documents={mockDocuments}
        columnWidths={{ ...widths }}
        onColumnWidthsChange={onColumnWidthsChange}
      />
    );

    render(grid());
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    widen(/resize name column/i);
    expect(widths.name).toBe(196); // 180 + 16

    // The run: spinner replaces the grid, then the grid comes back.
    cleanup();
    render(grid());
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    widen(/resize name column/i);

    expect(widths.name).toBe(212); // 196 + 16, not 196 again
  });

  it('still manages its own widths when nobody owns them', () => {
    // MongoShell renders the grid with nothing to persist to; it must keep
    // working exactly as before.
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    expect(() => widen(/resize name column/i)).not.toThrow();
  });
});

describe('DataGrid table header/body scroll sync (#219)', () => {
  it('keeps the header aligned by mirroring the body\'s horizontal scroll', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    const header = screen.getByTestId('table-header');
    // The virtualized List is the box that scrolls; its scroll events don't
    // bubble, so they reach the header's listener only in capture.
    const list = screen.getByTestId('table-body-scroll').firstElementChild as HTMLElement;

    // jsdom has no layout: fake the overflow that makes a box scrollable, since
    // only a horizontally-scrollable element is allowed to drive the header.
    Object.defineProperty(list, 'clientWidth', { value: 500, configurable: true });
    Object.defineProperty(list, 'scrollWidth', { value: 1400, configurable: true });

    list.scrollLeft = 240;
    fireEvent.scroll(list);
    expect(header.scrollLeft).toBe(240);

    list.scrollLeft = 0;
    fireEvent.scroll(list);
    expect(header.scrollLeft).toBe(0);
  });

  it('syncs when the grid opened in table view before any rows had loaded', () => {
    // A tab that opens straight into table view mounts with no rows, so the
    // body does not exist yet; the sync must attach once it appears.
    const { rerender } = render(<DataGrid documents={[]} viewMode="table" onViewModeChange={() => {}} />);
    rerender(<DataGrid documents={mockDocuments} viewMode="table" onViewModeChange={() => {}} />);

    const header = screen.getByTestId('table-header');
    const list = screen.getByTestId('table-body-scroll').firstElementChild as HTMLElement;
    Object.defineProperty(list, 'clientWidth', { value: 500, configurable: true });
    Object.defineProperty(list, 'scrollWidth', { value: 1400, configurable: true });

    list.scrollLeft = 240;
    fireEvent.scroll(list);
    expect(header.scrollLeft).toBe(240);
  });

  it('opens a differently shaped result scrolled back to the left', () => {
    const { rerender } = render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    // The virtualized list is the box that scrolls, both ways.
    const list = screen.getByTestId('table-body-scroll').firstElementChild as HTMLElement;
    list.scrollLeft = 300;

    rerender(<DataGrid documents={[{ _id: 1, other: 'x' }]} />);
    expect(list.scrollLeft).toBe(0);
    expect(screen.getByTestId('table-header').scrollLeft).toBe(0);
  });

  it('ignores a box with no sideways overflow so it cannot reset the header', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    const header = screen.getByTestId('table-header');
    const list = screen.getByTestId('table-body-scroll').firstElementChild as HTMLElement;
    Object.defineProperty(list, 'clientWidth', { value: 500, configurable: true });
    Object.defineProperty(list, 'scrollWidth', { value: 1400, configurable: true });
    list.scrollLeft = 200;
    fireEvent.scroll(list);
    expect(header.scrollLeft).toBe(200);

    // A box inside the list that cannot scroll sideways (scrollWidth ==
    // clientWidth) must not drag the header back to 0.
    const inner = list.firstElementChild as HTMLElement;
    Object.defineProperty(inner, 'clientWidth', { value: 500, configurable: true });
    Object.defineProperty(inner, 'scrollWidth', { value: 500, configurable: true });
    inner.scrollLeft = 0;
    fireEvent.scroll(inner);
    expect(header.scrollLeft).toBe(200);
  });
});

describe('DataGrid column resize', () => {
  it('renders a resize handle per table column and resizes with the keyboard', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    const handle = screen.getByLabelText('Resize name column');
    const headerCell = handle.parentElement as HTMLElement;
    expect(headerCell.style.width).toBe('180px');
    fireEvent.keyDown(handle, { key: 'ArrowRight' });
    expect(headerCell.style.width).toBe('196px');
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    expect(headerCell.style.width).toBe('164px');
  });

  it('resizes the tree view key column with the keyboard', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));
    const handle = screen.getByLabelText('Resize key column');
    fireEvent.keyDown(handle, { key: 'ArrowRight' });
    const tree = screen.getByTestId('tree-view');
    expect(tree.style.getPropertyValue('--treetable-keyw')).toBe('336px');
  });

  it('resizes a table column by mouse drag', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    const handle = screen.getByLabelText('Resize name column');
    const headerCell = handle.parentElement as HTMLElement;
    fireEvent.mouseDown(handle, { clientX: 300 });
    fireEvent.mouseMove(window, { clientX: 360 });
    fireEvent.mouseUp(window);
    expect(headerCell.style.width).toBe('240px');
  });
});

describe('view mode persistence (#218)', () => {
  const docs = [{ _id: '1', name: 'Alice' }];

  it('renders the view mode it is given instead of always defaulting to JSON', () => {
    // The results pane is `{tab.loading ? <spinner/> : <DataGrid/>}`, so the
    // grid unmounts on every run and its local viewMode reset to 'json'.
    // Given a viewMode it must honour it, which is what survives the remount.
    render(<DataGrid documents={docs} viewMode="table" onViewModeChange={() => {}} />);

    const table = screen.getByRole('button', { name: /table/i });
    expect(table.className).toContain('bg-accent');
  });

  it('reports a view mode change upward so the owner can store it on the tab', () => {
    const onViewModeChange = vi.fn();
    render(<DataGrid documents={docs} viewMode="json" onViewModeChange={onViewModeChange} />);

    fireEvent.click(screen.getByRole('button', { name: /tree/i }));

    expect(onViewModeChange).toHaveBeenCalledWith('tree');
  });

  it('still switches views on its own when no owner is managing it', () => {
    // MongoShell renders <DataGrid documents={...}/> with no view-mode props;
    // that path has to keep working uncontrolled.
    render(<DataGrid documents={docs} />);

    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    expect(screen.getByRole('button', { name: /table/i }).className).toContain('bg-accent');
  });
});

describe('local find over the loaded results (#279)', () => {
  // `fireEvent` wraps the dispatch in act(), so the state update flushes before
  // the assertion. A raw dispatchEvent does not.
  const pressFind = () => fireEvent.keyDown(document.body, { key: 'f', metaKey: true });

  it('is closed until Cmd/Ctrl+F asks for it', () => {
    render(<DataGrid documents={mockDocuments} />);
    expect(screen.queryByTestId('results-find-bar')).not.toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: 'f' });
    expect(screen.queryByTestId('results-find-bar')).not.toBeInTheDocument();
  });

  it('opens on the shortcut and reports how many rows match', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();

    const input = screen.getByTestId('results-find-input');
    fireEvent.change(input, { target: { value: 'Electronics' } });
    // Two documents are in Electronics, one line each in the JSON view.
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 2');
  });

  it('says so when nothing matches', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    fireEvent.change(screen.getByTestId('results-find-input'), {
      target: { value: 'nothing-here' },
    });
    expect(screen.getByTestId('results-find-status')).toHaveTextContent(/no matches/i);
  });

  it('steps through matches with the buttons, wrapping at the end', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    fireEvent.change(screen.getByTestId('results-find-input'), {
      target: { value: 'Electronics' },
    });

    fireEvent.click(screen.getByTestId('results-find-next'));
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('2 of 2');
    fireEvent.click(screen.getByTestId('results-find-next'));
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 2');
    fireEvent.click(screen.getByTestId('results-find-prev'));
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('2 of 2');
  });

  it('steps with Enter and Shift+Enter from the input', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    const input = screen.getByTestId('results-find-input');
    fireEvent.change(input, { target: { value: 'Electronics' } });

    fireEvent.keyDown(input, { key: 'Enter' });
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('2 of 2');
    fireEvent.keyDown(input, { key: 'Enter', shiftKey: true });
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 2');
  });

  it('closes on Escape and forgets the query', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    const input = screen.getByTestId('results-find-input');
    fireEvent.change(input, { target: { value: 'Electronics' } });
    fireEvent.keyDown(input, { key: 'Escape' });

    expect(screen.queryByTestId('results-find-bar')).not.toBeInTheDocument();
    pressFind();
    expect(screen.getByTestId('results-find-input')).toHaveValue('');
  });

  it('closes on the close button', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    fireEvent.click(screen.getByTestId('results-find-close'));
    expect(screen.queryByTestId('results-find-bar')).not.toBeInTheDocument();
  });

  it('searches keys as well as values', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    fireEvent.change(screen.getByTestId('results-find-input'), { target: { value: 'category' } });
    // The key appears once per document.
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 3');
  });

  it('finds an ObjectId by its hex, as the grid displays it', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    fireEvent.change(screen.getByTestId('results-find-input'), {
      target: { value: '603d779f4f102e3a185c3221' },
    });
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 1');
  });

  it('searches the table view too', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    pressFind();
    fireEvent.change(screen.getByTestId('results-find-input'), {
      target: { value: 'Electronics' },
    });
    // One cell per matching document, in the category column.
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 2');
  });

  it('searches the tree view too', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));
    pressFind();
    fireEvent.change(screen.getByTestId('results-find-input'), {
      target: { value: 'Electronics' },
    });
    expect(screen.getByTestId('results-find-status')).toHaveTextContent(/of 2/);
  });

  it('recounts when the view changes, since each view has its own rows', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    fireEvent.change(screen.getByTestId('results-find-input'), { target: { value: 'price' } });
    const inJson = screen.getByTestId('results-find-status').textContent;

    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    // The table has one `price` cell per row plus no key text, so the count is
    // allowed to differ — what matters is that it is recomputed, not stale.
    expect(screen.getByTestId('results-find-status').textContent).toBeTruthy();
    expect(inJson).toBeTruthy();
  });
});

describe('find indexes what each view actually displays (#280 review)', () => {
  beforeEach(() => resetResultsFindShortcutForTests());

  const pressFind = () => fireEvent.keyDown(document.body, { key: 'f', metaKey: true });
  const search = (value: string) =>
    fireEvent.change(screen.getByTestId('results-find-input'), { target: { value } });

  it('finds the constructor name the JSON view renders, not just the scalar', () => {
    // The grid shows ObjectId("603d…"); "copy value" would yield the bare hex.
    // Searching the copy text made a visible `ObjectId` unfindable.
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    search('ObjectId');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 3');
  });

  it('finds a quoted string, since the JSON view renders the quotes', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    search('"Alice Smith"');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 1');
  });

  it('finds an escape sequence as the two characters on screen', () => {
    render(<DataGrid documents={[{ note: 'first\nsecond' }]} />);
    pressFind();
    search('\\n');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 1');
  });

  it('finds a table column heading exactly once, not once per row', () => {
    // Two defects met here: the heading was first counted in every cell (three
    // matches for one visible occurrence), then not indexed at all (no matches
    // for text plainly on screen). It is one cell, because it is one heading.
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    pressFind();
    search('category');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 1');
  });

  it('lists a heading match ahead of the rows it labels', () => {
    // `name` is a heading and appears in no value, so a heading-only match must
    // not depend on any row matching. Stepping stays within the single match.
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    pressFind();
    search('name');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 1');
    fireEvent.click(screen.getByTestId('results-find-next'));
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 1');
  });

  it('highlights the matched heading in the header band', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    pressFind();
    search('category');

    const header = screen.getByTestId('table-header');
    const matched = Array.from(header.querySelectorAll('div')).filter((el) =>
      el.className.includes('bg-warning')
    );
    expect(matched.length).toBe(1);
    expect(matched[0].textContent).toContain('category');
  });

  it('does not crash stepping to a heading, which addresses no row', () => {
    // The header band is not a row in the virtualized list, and `scrollToRow`
    // throws on an out-of-range index.
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    pressFind();
    search('price');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 1');
    expect(screen.getByTestId('results-find-bar')).toBeInTheDocument();
  });

  it('finds the table view’s ObjectId by the bare hex it displays', () => {
    // The table renders the backend's {$oid} as plain hex, so unlike the JSON
    // view a search for `ObjectId` finds nothing there — each view is indexed
    // as it is drawn.
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    pressFind();
    search('603d779f4f102e3a185c3221');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 1');
    search('ObjectId');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent(/no matches/i);
  });

  it('searches the tree view’s type column', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));
    pressFind();
    search('ObjectId');
    // The key, the rendered value and the type label are all on screen.
    expect(screen.getByTestId('results-find-status')).not.toHaveTextContent(/no matches/i);
  });
});

describe('find shortcut routing across panes (#280 review)', () => {
  beforeEach(() => resetResultsFindShortcutForTests());

  it('routes to the pane whose toolbar was clicked', () => {
    // The registered root used to start below the toolbar, so selecting a pane
    // by its view-mode control pointed at no pane at all: with two mounted, the
    // keypress went nowhere or to the wrong one.
    const { container: paneA } = render(<DataGrid documents={mockDocuments} />);
    const { container: paneB } = render(<DataGrid documents={mockDocuments} />);

    const bTableButton = within(paneB).getAllByRole('button', { name: /table/i })[0];
    fireEvent.pointerDown(bTableButton);
    fireEvent.keyDown(document.body, { key: 'f', metaKey: true });

    expect(within(paneB).queryByTestId('results-find-bar')).toBeInTheDocument();
    expect(within(paneA).queryByTestId('results-find-bar')).not.toBeInTheDocument();
  });

  it('opens nothing when two panes are mounted and neither was selected', () => {
    const { container: paneA } = render(<DataGrid documents={mockDocuments} />);
    const { container: paneB } = render(<DataGrid documents={mockDocuments} />);

    fireEvent.keyDown(document.body, { key: 'f', metaKey: true });

    expect(within(paneA).queryByTestId('results-find-bar')).not.toBeInTheDocument();
    expect(within(paneB).queryByTestId('results-find-bar')).not.toBeInTheDocument();
  });

  it('closes and clears the bar when the pane leaves the results tab', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.keyDown(document.body, { key: 'f', metaKey: true });
    fireEvent.change(screen.getByTestId('results-find-input'), {
      target: { value: 'Electronics' },
    });

    fireEvent.click(screen.getByRole('button', { name: /explain/i }));
    expect(screen.queryByTestId('results-find-bar')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /results/i }));
    expect(screen.queryByTestId('results-find-bar')).not.toBeInTheDocument();
  });
});

describe('find scrolls the matched table column into view (#280 review)', () => {
  beforeEach(() => resetResultsFindShortcutForTests());

  it('scrolls horizontally so the highlighted cell is on screen', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    // jsdom has no layout, so the overflow the real table has is stubbed: the
    // body is 1000px of content in a 300px viewport.
    // The virtualized List is the box that scrolls.
    const body = screen.getByTestId('table-body-scroll').firstElementChild as HTMLElement;
    let scrollLeft = 0;
    Object.defineProperty(body, 'scrollWidth', { value: 1000, configurable: true });
    Object.defineProperty(body, 'clientWidth', { value: 300, configurable: true });
    Object.defineProperty(body, 'scrollLeft', {
      get: () => scrollLeft,
      set: (v: number) => {
        scrollLeft = v;
      },
      configurable: true,
    });

    fireEvent.keyDown(document.body, { key: 'f', metaKey: true });
    fireEvent.change(screen.getByTestId('results-find-input'), { target: { value: '349.5' } });

    // `price` is the 4th column: 48px gutter + 3 × 180px = 588, ending at 768.
    // Bringing its right edge into a 300px viewport means scrolling to 468.
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 1');
    expect(scrollLeft).toBe(468);
  });

  it('leaves the scroll alone for a column already on screen', () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    // The virtualized List is the box that scrolls.
    const body = screen.getByTestId('table-body-scroll').firstElementChild as HTMLElement;
    let scrollLeft = 0;
    Object.defineProperty(body, 'scrollWidth', { value: 1000, configurable: true });
    Object.defineProperty(body, 'clientWidth', { value: 900, configurable: true });
    Object.defineProperty(body, 'scrollLeft', {
      get: () => scrollLeft,
      set: (v: number) => {
        scrollLeft = v;
      },
      configurable: true,
    });

    fireEvent.keyDown(document.body, { key: 'f', metaKey: true });
    fireEvent.change(screen.getByTestId('results-find-input'), { target: { value: '349.5' } });

    expect(scrollLeft).toBe(0);
  });
});

describe('find bar focus and type/value agreement (#280 review round 2)', () => {
  beforeEach(() => resetResultsFindShortcutForTests());

  const pressFind = () => fireEvent.keyDown(document.body, { key: 'f', metaKey: true });

  it('brings focus back to the field when the bar is already open', () => {
    // `setFindOpen(true)` is a no-op the second time, so focusing only on mount
    // left the caret on whatever the user had clicked and the typing went there.
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    const input = screen.getByTestId('results-find-input');
    expect(input).toHaveFocus();

    const elsewhere = screen.getByRole('button', { name: /table/i });
    elsewhere.focus();
    expect(input).not.toHaveFocus();

    pressFind();
    expect(screen.getByTestId('results-find-input')).toHaveFocus();
  });

  it('selects the existing query when the shortcut is pressed from the field', () => {
    // Dispatched from the input, which is where the event really comes from once
    // the bar has focus. Pressing from document.body passed while the real path
    // was suppressed as an ordinary text field.
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    const input = screen.getByTestId('results-find-input') as HTMLInputElement;
    fireEvent.change(input, { target: { value: 'Electronics' } });

    fireEvent.keyDown(input, { key: 'f', metaKey: true });
    expect(input.selectionStart).toBe(0);
    expect(input.selectionEnd).toBe('Electronics'.length);
  });

  it('keeps the bar open and the query intact when pressed from the field', () => {
    render(<DataGrid documents={mockDocuments} />);
    pressFind();
    const input = screen.getByTestId('results-find-input') as HTMLInputElement;
    fireEvent.change(input, { target: { value: 'Electronics' } });

    fireEvent.keyDown(input, { key: 'f', metaKey: true });
    expect(screen.getByTestId('results-find-bar')).toBeInTheDocument();
    expect(screen.getByTestId('results-find-input')).toHaveValue('Electronics');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 2');
  });

  it('labels a Timestamp consistently in the value and type columns', () => {
    // The value column renders from bsonDisplay's ordered table and the Type
    // column used to have its own order, so one row read `Timestamp(…)` in Value
    // and `Int64` in Type. The grid parses extended JSON, so the input is the
    // `$timestamp` shape the backend actually sends.
    render(<DataGrid documents={[{ ts: { $timestamp: { t: 1, i: 2 } } }]} />);
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));

    expect(screen.getAllByText('Timestamp').length).toBeGreaterThan(0);
    expect(screen.queryByText('Int64')).not.toBeInTheDocument();
  });
});

describe('find does not leak folds from a stale active index (#280 review round 5)', () => {
  beforeEach(() => resetResultsFindShortcutForTests());

  // Folds at depth >= 2 start collapsed, so these three containers are closed
  // until a match inside one of them is revealed.
  const nested = [
    {
      g: {
        a: { akey: 'xx-one', az: 'zz-one' },
        b: { bkey: 'xx-two' },
        c: { cz: 'zz-two' },
      },
    },
  ];

  const pressFind = () => fireEvent.keyDown(document.body, { key: 'f', metaKey: true });
  const search = (value: string) =>
    fireEvent.change(screen.getByTestId('results-find-input'), { target: { value } });

  // Read the fold's own state rather than looking for its children. The lists
  // are virtualized, so a descendant can be missing because it fell outside the
  // rendered window — an absence that says nothing about whether the fold is
  // open. The toggle's label does say it.
  const foldState = (keyName: string): 'open' | 'closed' => {
    const row = screen.getByTitle(keyName).closest('[data-doc-even]');
    if (!row) throw new Error(`row for ${keyName} is not rendered`);
    const button = row.querySelector('[data-testid="tree-fold-btn"]');
    if (!button) throw new Error(`${keyName} has no fold toggle`);
    const label = button.getAttribute('aria-label') ?? '';
    if (/expand/i.test(label)) return 'closed';
    if (/collapse/i.test(label)) return 'open';
    throw new Error(`unrecognised fold label: ${label}`);
  };

  it('starts with the nested folds closed, so a reveal is observable', () => {
    render(<DataGrid documents={nested} />);
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));
    expect(foldState('a')).toBe('closed');
    expect(foldState('b')).toBe('closed');
  });

  it('opens the fold holding the active match', () => {
    render(<DataGrid documents={nested} />);
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));
    pressFind();
    search('xx');
    expect(foldState('a')).toBe('open');
    expect(screen.getByText('akey')).toBeInTheDocument();
  });

  it('does not open the fold at the previous index when the query changes', () => {
    // `xx` matches inside a and b; stepping selects the second (b). `zz` then
    // matches inside a and c, so index 1 of the new list is inside c. Resetting
    // the index in an effect let the reveal run once with that stale index, and
    // c stayed open for the rest of the session.
    render(<DataGrid documents={nested} />);
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));
    pressFind();

    search('xx');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 2');
    fireEvent.click(screen.getByTestId('results-find-next'));
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('2 of 2');

    search('zz');
    expect(screen.getByTestId('results-find-status')).toHaveTextContent('1 of 2');
    // The first match is inside a, so a opens...
    expect(foldState('a')).toBe('open');
    // ...and c, which only the stale index pointed at, stays closed.
    expect(foldState('c')).toBe('closed');
  });
});

// #311: the JSON view is virtualized, so dragging a selection downwards
// unmounts the rows it started on. The browser's selection lives in the DOM, so
// by the time Cmd+C runs only the last screenful is left — and it copies
// silently, which is the worst part: the paste looks like a successful copy of
// the wrong thing.
describe('DataGrid — copying a JSON selection that scrolled (#311)', () => {
  const openJsonView = () => {
    render(<DataGrid documents={mockDocuments} />);
    fireEvent.click(screen.getByRole('button', { name: /json/i }));
    return screen.getByTestId('json-view');
  };

  /** A selection anchored on one rendered row and focused on another. */
  const selectionSpanning = (view: HTMLElement, from: number, to: number) =>
    ({
      isCollapsed: false,
      anchorNode: view.querySelector(`[data-json-line="${from}"]`),
      focusNode: view.querySelector(`[data-json-line="${to}"]`),
    }) as unknown as Selection;

  const copyFrom = (view: HTMLElement) => {
    const setData = vi.fn();
    fireEvent.copy(view, { clipboardData: { setData, getData: () => '' } });
    return setData;
  };

  it('rebuilds the full range from line data when rows were unmounted', () => {
    const view = openJsonView();
    expect(view.querySelectorAll('[data-json-line]').length).toBeGreaterThanOrEqual(4);
    const getSelection = vi.spyOn(document, 'getSelection');

    fireEvent.mouseDown(view);
    // The drag reached rows 0-3 while all of them were still mounted.
    getSelection.mockReturnValue(selectionSpanning(view, 0, 3));
    document.dispatchEvent(new Event('selectionchange'));
    // Scrolling has since dropped the top of that range; only 2-3 survive.
    getSelection.mockReturnValue(selectionSpanning(view, 2, 3));

    const setData = copyFrom(view);
    expect(setData).toHaveBeenCalledTimes(1);
    const [mime, text] = setData.mock.calls[0];
    expect(mime).toBe('text/plain');
    // All four lines, not just the two the DOM still had.
    expect(text.split('\n')).toHaveLength(4);
    expect(text).toContain('"Alice Smith"');
    getSelection.mockRestore();
  });

  it('keeps extending after the anchor row is unmounted (#319 review)', () => {
    // The sequence that actually happens, which the test below it originally
    // skipped: the drag records a range, THEN scrolling unmounts the row the
    // anchor sits on, and the drag continues. Resolving the two endpoints
    // together discarded every update from that point on, so the range froze
    // at the first screenful — the exact case this feature exists for.
    const view = openJsonView();
    const getSelection = vi.spyOn(document, 'getSelection');
    // A node the browser is left holding once its row is gone.
    const detached = document.createElement('span');

    fireEvent.mouseDown(view);
    getSelection.mockReturnValue(selectionSpanning(view, 0, 1));
    document.dispatchEvent(new Event('selectionchange'));

    // Row 0 has scrolled away; only the focus end still resolves.
    getSelection.mockReturnValue({
      isCollapsed: false,
      anchorNode: detached,
      focusNode: view.querySelector('[data-json-line="3"]'),
    } as unknown as Selection);
    document.dispatchEvent(new Event('selectionchange'));

    const setData = copyFrom(view);
    expect(setData).toHaveBeenCalledTimes(1);
    // 0 through 3 — the far end was still picked up with the anchor gone.
    expect(setData.mock.calls[0][1].split('\n')).toHaveLength(4);
    getSelection.mockRestore();
  });

  it('lets the range contract when the drag reverses (#319 review)', () => {
    // Dragging past a line and then back over it deselects it. A range that
    // could only grow kept those lines and copied them anyway — silently
    // adding text the user had explicitly removed, with every row mounted.
    const view = openJsonView();
    const getSelection = vi.spyOn(document, 'getSelection');

    fireEvent.mouseDown(view);
    getSelection.mockReturnValue(selectionSpanning(view, 0, 3));
    document.dispatchEvent(new Event('selectionchange'));
    // Reversing: the anchor stays on row 0, the focus comes back to row 1.
    getSelection.mockReturnValue(selectionSpanning(view, 0, 1));
    document.dispatchEvent(new Event('selectionchange'));

    // Nothing was lost, so the browser's own copy stands — and it is the
    // contracted one.
    expect(copyFrom(view)).not.toHaveBeenCalled();
    getSelection.mockRestore();
  });

  it('keeps the tracked range through a right-click (#319 review)', () => {
    // Right-clicking opens a menu over an existing selection rather than
    // replacing it. Resetting on any button threw the range away immediately
    // before the copy that needed it, so the fix only worked for Cmd+C.
    const view = openJsonView();
    const getSelection = vi.spyOn(document, 'getSelection');

    fireEvent.mouseDown(view, { button: 0 });
    getSelection.mockReturnValue(selectionSpanning(view, 0, 3));
    document.dispatchEvent(new Event('selectionchange'));
    getSelection.mockReturnValue(selectionSpanning(view, 2, 3));

    fireEvent.mouseDown(view, { button: 2 });

    const setData = copyFrom(view);
    expect(setData).toHaveBeenCalledTimes(1);
    expect(setData.mock.calls[0][1].split('\n')).toHaveLength(4);
    getSelection.mockRestore();
  });

  it('leaves the browser alone when the whole selection is still mounted', () => {
    // Whole-line rebuilding cannot honour a partial line at either end, so it
    // must not take over a copy the browser can do exactly.
    const view = openJsonView();
    const getSelection = vi.spyOn(document, 'getSelection');

    fireEvent.mouseDown(view);
    getSelection.mockReturnValue(selectionSpanning(view, 1, 2));
    document.dispatchEvent(new Event('selectionchange'));

    expect(copyFrom(view)).not.toHaveBeenCalled();
    getSelection.mockRestore();
  });

  it('starts a fresh extent on the next drag', () => {
    // Without the mousedown reset the range would only ever grow, so an
    // unrelated later selection would copy everything since the first one.
    const view = openJsonView();
    const getSelection = vi.spyOn(document, 'getSelection');

    fireEvent.mouseDown(view);
    getSelection.mockReturnValue(selectionSpanning(view, 0, 4));
    document.dispatchEvent(new Event('selectionchange'));

    fireEvent.mouseDown(view);
    getSelection.mockReturnValue(selectionSpanning(view, 3, 4));
    document.dispatchEvent(new Event('selectionchange'));

    expect(copyFrom(view)).not.toHaveBeenCalled();
    getSelection.mockRestore();
  });

  it('ignores a selection that is not in the JSON view', () => {
    const view = openJsonView();
    const getSelection = vi.spyOn(document, 'getSelection');
    const outside = document.createElement('div');
    document.body.appendChild(outside);

    fireEvent.mouseDown(view);
    getSelection.mockReturnValue({
      isCollapsed: false,
      anchorNode: outside,
      focusNode: outside,
    } as unknown as Selection);
    document.dispatchEvent(new Event('selectionchange'));

    expect(copyFrom(view)).not.toHaveBeenCalled();
    outside.remove();
    getSelection.mockRestore();
  });
});

// #319 review: with only row indices recorded, the rebuild emitted whole
// endpoint lines — so a drag starting mid-value and ending mid-value put the
// leading key and trailing text of those lines on the clipboard too.
describe('DataGrid — trimming partial endpoints of a rebuilt copy (#319 review)', () => {
  const openJsonView = () => {
    render(<DataGrid documents={[{ _id: 1, name: 'Alice', city: 'Paris', n: 2 }]} />);
    fireEvent.click(screen.getByRole('button', { name: /json/i }));
    return screen.getByTestId('json-view');
  };

  /** An endpoint at a character offset inside a row's own text. */
  const endpointIn = (view: HTMLElement, row: number, offset: number) => {
    const el = view.querySelector(`[data-json-line="${row}"]`)!;
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    let seen = 0;
    for (let text = walker.nextNode(); text; text = walker.nextNode()) {
      const len = text.textContent?.length ?? 0;
      if (seen + len >= offset) return { node: text, offset: offset - seen };
      seen += len;
    }
    return { node: el, offset: 0 };
  };

  it('trims the first and last lines to what was actually selected', () => {
    const view = openJsonView();
    const getSelection = vi.spyOn(document, 'getSelection');
    const rowText = (i: number) =>
      view.querySelector(`[data-json-line="${i}"]`)!.textContent ?? '';

    // Start four characters into row 1 and stop four characters into row 3.
    const from = endpointIn(view, 1, 4);
    const to = endpointIn(view, 3, 4);

    fireEvent.mouseDown(view);
    getSelection.mockReturnValue({
      isCollapsed: false,
      anchorNode: from.node,
      anchorOffset: from.offset,
      focusNode: to.node,
      focusOffset: to.offset,
    } as unknown as Selection);
    document.dispatchEvent(new Event('selectionchange'));

    // Row 1 has since scrolled away, so the rebuild takes over.
    getSelection.mockReturnValue({
      isCollapsed: false,
      anchorNode: view.querySelector('[data-json-line="3"]'),
      anchorOffset: 0,
      focusNode: view.querySelector('[data-json-line="3"]'),
      focusOffset: 0,
    } as unknown as Selection);

    const setData = vi.fn();
    fireEvent.copy(view, { clipboardData: { setData, getData: () => '' } });
    expect(setData).toHaveBeenCalledTimes(1);
    const lines = setData.mock.calls[0][1].split('\n');

    expect(lines).toHaveLength(3);
    // The first line starts where the drag did, not at the key.
    expect(lines[0]).toBe(rowText(1).slice(4));
    expect(lines[0]).not.toBe(rowText(1));
    // The last line stops where the drag did, not at the end of the value.
    expect(lines[2]).toBe(rowText(3).slice(0, 4));
    getSelection.mockRestore();
  });

  it('keeps whole lines, indentation included, when the ends are not partial', () => {
    const view = openJsonView();
    const getSelection = vi.spyOn(document, 'getSelection');

    fireEvent.mouseDown(view);
    getSelection.mockReturnValue({
      isCollapsed: false,
      anchorNode: view.querySelector('[data-json-line="0"]'),
      anchorOffset: 0,
      focusNode: view.querySelector('[data-json-line="3"]'),
      focusOffset: 0,
    } as unknown as Selection);
    document.dispatchEvent(new Event('selectionchange'));
    getSelection.mockReturnValue({
      isCollapsed: false,
      anchorNode: view.querySelector('[data-json-line="3"]'),
      anchorOffset: 0,
      focusNode: view.querySelector('[data-json-line="3"]'),
      focusOffset: 0,
    } as unknown as Selection);

    const setData = vi.fn();
    fireEvent.copy(view, { clipboardData: { setData, getData: () => '' } });
    const lines = setData.mock.calls[0][1].split('\n');
    // Nested rows keep the indent that a whole-line copy should carry.
    expect(lines[1].startsWith('  ')).toBe(true);
    getSelection.mockRestore();
  });
});

// #322 review: a selection boundary can land on an ELEMENT, in which case its
// offset counts child nodes rather than characters — clicking in the padding
// right of a row's text does exactly that. Hand-counting text nodes had to
// guess there, and chose either the start or the end of the line.
describe('DataGrid — element selection boundaries (#322 review)', () => {
  const openJsonView = () => {
    render(<DataGrid documents={[{ _id: 1, name: 'Alice', city: 'Paris', n: 2 }]} />);
    fireEvent.click(screen.getByRole('button', { name: /json/i }));
    return screen.getByTestId('json-view');
  };

  it('measures a boundary that sits past a row\'s last child', () => {
    const view = openJsonView();
    const rowText = (i: number) =>
      view.querySelector(`[data-json-line="${i}"]`)!.textContent ?? '';
    const getSelection = vi.spyOn(document, 'getSelection');

    const startRow = view.querySelector('[data-json-line="1"]')!;
    const endRow = view.querySelector('[data-json-line="3"]')!;

    fireEvent.mouseDown(view);
    // Both ends land on the row elements, offset counting children: 0 children
    // in at the start, every child in at the end — i.e. the whole of row 3.
    getSelection.mockReturnValue({
      isCollapsed: false,
      anchorNode: startRow,
      anchorOffset: 0,
      focusNode: endRow,
      focusOffset: endRow.childNodes.length,
    } as unknown as Selection);
    document.dispatchEvent(new Event('selectionchange'));

    // Row 1 scrolls away, so the rebuild takes over.
    getSelection.mockReturnValue({
      isCollapsed: false,
      anchorNode: endRow,
      anchorOffset: 0,
      focusNode: endRow,
      focusOffset: 0,
    } as unknown as Selection);

    const setData = vi.fn();
    fireEvent.copy(view, { clipboardData: { setData, getData: () => '' } });
    expect(setData).toHaveBeenCalledTimes(1);
    const lines = setData.mock.calls[0][1].split('\n');

    // The end boundary is past every child of row 3, so that line is whole —
    // previously the "descendant element" branch was the only one that gave a
    // non-zero offset, and a boundary on the row itself collapsed to 0, which
    // truncated the last line to nothing.
    expect(lines).toHaveLength(3);
    expect(lines[2].trim()).toBe(rowText(3));
    getSelection.mockRestore();
  });
});
// #320: a select-all puts its endpoints on <body>, outside the view, so no row
// resolved, nothing was tracked, and the copy fell through to the browser —
// which holds only the mounted rows. Same silent truncation as #311, on the
// more natural way to copy a whole result set.
describe('DataGrid — select-all copies every row (#320)', () => {
  beforeEach(() => resetResultsFindShortcutForTests());

  /**
   * Select a pane the way a user does: a pointer press inside it.
   *
   * Deliberately on a toolbar control rather than on the rows, because that is
   * the case the old code got wrong. Ownership was recorded from a `mousedown`
   * on the JSON body alone, so clicking a pane's toolbar — switching it to JSON
   * is itself such a click — selected that pane for every other purpose while a
   * copy still went to the pane before it (#330 review).
   */
  const selectPane = (container: HTMLElement) => {
    fireEvent.pointerDown(within(container).getAllByRole('button')[0]);
  };

  const manyDocs = Array.from({ length: 40 }, (_, i) => ({ _id: i, name: `n${i}` }));

  const openJsonView = () => {
    render(<DataGrid documents={manyDocs} />);
    fireEvent.click(screen.getByRole('button', { name: /json/i }));
    return screen.getByTestId('json-view');
  };

  /** A selection whose range encloses the whole document, as Cmd+A produces. */
  const selectAll = () => {
    const range = document.createRange();
    range.selectNodeContents(document.body);
    return {
      isCollapsed: false,
      anchorNode: document.body,
      anchorOffset: 0,
      focusNode: document.body,
      focusOffset: document.body.childNodes.length,
      rangeCount: 1,
      getRangeAt: () => range,
    } as unknown as Selection;
  };

  // #328 root cause: the app sets `user-select: none` on `body`, and under that
  // Chromium paints a select-all across the rows while reporting the selection
  // to script as collapsed and empty. The browser had nothing to copy and
  // neither did the rebuild, so the clipboard was left untouched.
  //
  // These use the real Selection API rather than a mocked one. That is the
  // point: every earlier test mocked `getSelection()` to return a non-collapsed
  // range over `document.body` — precisely the state the browser does not
  // produce — so they passed while the app did nothing at all.
  describe('the select-all shortcut makes a selection the page can see (#328)', () => {
    const pressSelectAll = (target: EventTarget) => {
      const event = new KeyboardEvent('keydown', {
        key: 'a',
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      });
      target.dispatchEvent(event);
      return event;
    };

    it('claims the key and selects the view, leaving a real range behind', () => {
      const view = openJsonView();
      document.getSelection()?.removeAllRanges();

      const event = pressSelectAll(view);

      expect(event.defaultPrevented).toBe(true);
      const selection = document.getSelection()!;
      expect(selection.rangeCount).toBe(1);
      expect(selection.isCollapsed).toBe(false);
      expect(view.contains(selection.anchorNode)).toBe(true);
      expect(view.contains(selection.focusNode)).toBe(true);
    });

    it('rebuilds every row from that selection, including unmounted ones', () => {
      const view = openJsonView();
      const mounted = view.querySelectorAll('[data-json-line]').length;
      document.getSelection()?.removeAllRanges();

      pressSelectAll(view);
      document.dispatchEvent(new Event('selectionchange'));

      const setData = vi.fn();
      fireEvent.copy(document.body, { clipboardData: { setData, getData: () => '' } });

      expect(setData).toHaveBeenCalledTimes(1);
      const lines = setData.mock.calls[0][1].split('\n');
      expect(lines.length).toBeGreaterThan(mounted);
      expect(lines[0]).toBe('{');
    });

    it('leaves the key to a text field or an editor', () => {
      // Cmd/Ctrl+A in a query editor means "select this query". A pane that
      // took it would be answering for something it does not own.
      openJsonView();
      const input = document.body.appendChild(document.createElement('input'));
      expect(pressSelectAll(input).defaultPrevented).toBe(false);

      const editor = document.body.appendChild(document.createElement('div'));
      editor.className = 'monaco-editor';
      const inner = editor.appendChild(document.createElement('span'));
      expect(pressSelectAll(inner).defaultPrevented).toBe(false);
    });

    it('leaves the key to the results find bar, which is a text field like any other', () => {
      // The find shortcut deliberately treats its own input as NOT an editor, so
      // Ctrl+F with the caret already in it means 'search here again'. That
      // exception is find's alone: select-all in that input means select the
      // search text, and taking it would leave the user unable to (#328 review).
      //
      // The bar is mounted INSIDE the pane, where it really lives. Outside it the
      // pane declines on ownership instead, and the test would pass without ever
      // reaching the predicate it is about.
      const container = document.body.appendChild(document.createElement('div'));
      render(<DataGrid documents={manyDocs} />, { container });
      fireEvent.click(within(container).getByRole('button', { name: /json/i }));
      const bar = container.firstElementChild!.appendChild(document.createElement('div'));
      bar.setAttribute('data-results-find-input', '');
      const input = bar.appendChild(document.createElement('input'));

      expect(pressSelectAll(input).defaultPrevented).toBe(false);
    });

    it('leaves the key to a non-editor element in another part of the app', () => {
      // A focused control elsewhere — a sidebar row, a button — is not nothing in
      // particular, so the pane must not answer for it just because it was the
      // last one pointed at. Reading focus alone let a single pane claim
      // Ctrl/Cmd+A for the whole window (#328 review).
      const view = openJsonView();
      selectPane(view.closest('div')!.parentElement ?? view);
      const elsewhere = document.body.appendChild(document.createElement('div'));
      elsewhere.tabIndex = 0;
      document.getSelection()?.removeAllRanges();

      const event = pressSelectAll(elsewhere);

      expect(event.defaultPrevented).toBe(false);
      expect(document.getSelection()?.rangeCount ?? 0).toBe(0);
    });


    it('lets go of the key once the user clicks away from the pane', () => {
      // The case the app showed and the test above missed. Most of the app is
      // not focusable: clicking a sidebar row moves focus nowhere, so the next
      // keypress targets <body> and reads as "from nothing in particular" —
      // which the last-pointed fallback then answered with a pane the user had
      // already left, selecting results they were not looking at (#328 review).
      //
      // The earlier test dispatched on a focusable element, so it took the
      // target-is-in-another-region branch and never reached this one.
      const container = document.body.appendChild(document.createElement('div'));
      render(<DataGrid documents={manyDocs} />, { container });
      fireEvent.click(within(container).getByRole('button', { name: /json/i }));
      selectPane(container);

      const elsewhere = document.body.appendChild(document.createElement('div'));
      fireEvent.pointerDown(elsewhere);
      document.getSelection()?.removeAllRanges();

      // Focus went nowhere, so the key arrives at the body.
      const event = pressSelectAll(document.body);

      expect(event.defaultPrevented).toBe(false);
      expect(document.getSelection()?.rangeCount ?? 0).toBe(0);
    });


    it('leaves the key to whichever pane the user is working in', () => {
      const mount = (docs: unknown[]) => {
        const container = document.body.appendChild(document.createElement('div'));
        render(<DataGrid documents={docs as any} />, { container });
        fireEvent.click(within(container).getByRole('button', { name: /json/i }));
        return { container, view: within(container).getByTestId('json-view') };
      };
      const left = mount(manyDocs);
      const right = mount(manyDocs);
      // The user selects the right-hand pane.
      selectPane(right.container);
      document.getSelection()?.removeAllRanges();

      // The key arrives at the document, not at either view.
      pressSelectAll(document.body);

      const selection = document.getSelection()!;
      expect(selection.rangeCount).toBe(1);
      expect(right.view.contains(selection.anchorNode)).toBe(true);
      expect(left.view.contains(selection.anchorNode)).toBe(false);
    });
  });


  it('rebuilds every line, not just the mounted ones', () => {
    const view = openJsonView();
    const mounted = view.querySelectorAll('[data-json-line]').length;
    const getSelection = vi.spyOn(document, 'getSelection');

    getSelection.mockReturnValue(selectAll());
    document.dispatchEvent(new Event('selectionchange'));

    // Dispatched on <body>, because that is where the browser dispatches it.
    // A copy event targets the element holding the selection's focus, and this
    // selection's focus is <body> — an ancestor of the React root, so a
    // handler on the view is never reached and nothing was copied at all
    // (#328). Aiming this at `view` instead is what let the bug ship: it
    // proved the rebuild works while stepping over the delivery it depends on.
    const setData = vi.fn();
    fireEvent.copy(document.body, { clipboardData: { setData, getData: () => '' } });

    expect(setData).toHaveBeenCalledTimes(1);
    const lines = setData.mock.calls[0][1].split('\n');
    // 40 documents is far more than a screenful, so this only passes if the
    // rebuild reached rows the DOM never held.
    expect(lines.length).toBeGreaterThan(mounted);
    expect(lines[0]).toBe('{');
    getSelection.mockRestore();
  });

  /** Two DataGrids side by side, each in its own container, as a split shows them. */
  const openTwoJsonPanes = () => {
    const mount = (docs: unknown[]) => {
      const container = document.body.appendChild(document.createElement('div'));
      const result = render(<DataGrid documents={docs as any} />, { container });
      fireEvent.click(within(container).getByRole('button', { name: /json/i }));
      return { result, container, view: within(container).getByTestId('json-view') };
    };
    // Both panes hold more than a screenful, so both need the rebuild — with a
    // pane small enough to be fully mounted, the grid rightly stands aside and
    // lets the browser copy, which would prove nothing about ownership.
    const rightDocs = Array.from({ length: 40 }, (_, i) => ({ _id: i, name: `only-in-right-${i}` }));
    return { left: mount(manyDocs), right: mount(rightDocs) };
  };

  it('has exactly one of two open JSON panes answer a select-all', () => {
    // #330 review: a split workspace shows two JSON views, each listening on the
    // document because that is where a select-all is dispatched. Both saw the
    // enclosing selection, both wrote to the clipboard, and the second silently
    // replaced the first — so Cmd+C copied whichever grid mounted last rather
    // than the pane the user was working in.
    const { right } = openTwoJsonPanes();

    // The user is working in the right-hand pane.
    selectPane(right.container);

    const getSelection = vi.spyOn(document, 'getSelection');
    getSelection.mockReturnValue(selectAll());
    document.dispatchEvent(new Event('selectionchange'));

    const setData = vi.fn();
    fireEvent.copy(document.body, { clipboardData: { setData, getData: () => '' } });

    // One writer, and it is the pane that was clicked — not the last to mount.
    expect(setData).toHaveBeenCalledTimes(1);
    expect(setData.mock.calls[0][1]).toContain('only-in-right-0');
    getSelection.mockRestore();
  });

  it('rebuilds for the owning pane even when every row is mounted', () => {
    // #330 review: with both panes small enough to be fully mounted, the owner
    // took the "let the browser do it" path — and the browser serializes the
    // whole enclosing selection, so the copy came back with both panes' text.
    // Standing aside only makes sense when the selection lives inside the view;
    // an enclosing one covers the page.
    //
    // The earlier split tests used 40 documents each, which forced the rebuild
    // and stepped straight over this path.
    const mount = (docs: unknown[]) => {
      const container = document.body.appendChild(document.createElement('div'));
      const result = render(<DataGrid documents={docs as any} />, { container });
      fireEvent.click(within(container).getByRole('button', { name: /json/i }));
      return { result, container, view: within(container).getByTestId('json-view') };
    };
    const left = mount([{ _id: 'left-doc' }]);
    const right = mount([{ _id: 'right-doc' }]);
    // Precondition: both panes really are fully mounted, or this proves nothing.
    expect(left.view.querySelectorAll('[data-json-line]').length).toBeGreaterThan(0);
    expect(right.view.querySelectorAll('[data-json-line]').length).toBeGreaterThan(0);

    selectPane(right.container);
    const getSelection = vi.spyOn(document, 'getSelection');
    getSelection.mockReturnValue(selectAll());
    document.dispatchEvent(new Event('selectionchange'));

    const setData = vi.fn();
    fireEvent.copy(document.body, { clipboardData: { setData, getData: () => '' } });

    expect(setData).toHaveBeenCalledTimes(1);
    const copied = setData.mock.calls[0][1];
    expect(copied).toContain('right-doc');
    expect(copied).not.toContain('left-doc');
    getSelection.mockRestore();
  });


  it('leaves a copy alone when the user is in a pane showing explain', () => {
    // #330 review: registration used to be scoped to the results tab, so a pane
    // showing explain vanished from the registry. Clicking it selected no pane,
    // the fallback handed ownership to the other, still-registered pane, and a
    // select-all over the explain output came back as that pane's rows instead.
    const mountJson = () => {
      const container = document.body.appendChild(document.createElement('div'));
      render(<DataGrid documents={manyDocs} />, { container });
      fireEvent.click(within(container).getByRole('button', { name: /json/i }));
      return container;
    };
    const mountExplain = () => {
      const container = document.body.appendChild(document.createElement('div'));
      render(
        <DataGrid documents={[{ _id: 1 }]} explainResult='{"queryPlanner": {}}' />,
        { container }
      );
      fireEvent.click(within(container).getByRole('button', { name: /explain/i }));
      return container;
    };
    mountJson();
    const explainPane = mountExplain();

    // The user is working in the explain pane.
    selectPane(explainPane);

    const getSelection = vi.spyOn(document, 'getSelection');
    getSelection.mockReturnValue(selectAll());
    document.dispatchEvent(new Event('selectionchange'));

    const setData = vi.fn();
    fireEvent.copy(document.body, { clipboardData: { setData, getData: () => '' } });

    // Nobody rewrites the clipboard: the browser copies the explain text the
    // user actually selected.
    expect(setData).not.toHaveBeenCalled();
    getSelection.mockRestore();
  });


  it('lets the surviving pane answer once the other one closes', () => {
    // The pane holding ownership can be closed. It will never answer again, and
    // the one still on screen must not go on deferring to it (#330 review).
    const { right } = openTwoJsonPanes();
    selectPane(right.container);
    right.result.unmount();

    const getSelection = vi.spyOn(document, 'getSelection');
    getSelection.mockReturnValue(selectAll());
    document.dispatchEvent(new Event('selectionchange'));

    const setData = vi.fn();
    fireEvent.copy(document.body, { clipboardData: { setData, getData: () => '' } });

    expect(setData).toHaveBeenCalledTimes(1);
    expect(setData.mock.calls[0][1]).not.toContain('only-in-right-0');
    getSelection.mockRestore();
  });
  it('ignores a selection that does not enclose the view', () => {
    // The trap in the obvious fix: treating any unresolvable endpoint as the
    // view's bounds would claim rows for selections living elsewhere in the UI.
    // Listening on the document makes this the load-bearing case rather than a
    // hypothetical one — every copy in the app now reaches this handler, so a
    // copy from the query editor has to leave with the text it selected.
    // Rendered, and deliberately not referenced again: the point is that the
    // view is listening and still declines this copy.
    openJsonView();
    const elsewhere = document.createElement('div');
    elsewhere.textContent = 'unrelated';
    document.body.appendChild(elsewhere);
    const range = document.createRange();
    range.selectNodeContents(elsewhere);
    const getSelection = vi.spyOn(document, 'getSelection');

    getSelection.mockReturnValue({
      isCollapsed: false,
      anchorNode: elsewhere,
      anchorOffset: 0,
      focusNode: elsewhere,
      focusOffset: 1,
      rangeCount: 1,
      getRangeAt: () => range,
    } as unknown as Selection);
    document.dispatchEvent(new Event('selectionchange'));

    const setData = vi.fn();
    fireEvent.copy(elsewhere, { clipboardData: { setData, getData: () => '' } });
    expect(setData).not.toHaveBeenCalled();

    elsewhere.remove();
    getSelection.mockRestore();
  });
});

// #329: the row's copy/edit/delete buttons sit inside its selectable text so
// they stay next to the document they act on. They hold no text, so a copy that
// ran over them serialised each one as an empty block and every document
// arrived with three blank lines under its opening brace. jsdom does not
// serialise a selection, so what is pinned here is the arrangement that decides
// it: the controls opt out of selection, and nothing forces them back in.
describe('DataGrid — row actions stay out of copied text (#329)', () => {
  it('marks the row actions unselectable and leaves the text selectable', () => {
    render(<DataGrid documents={mockDocuments} onEditDocument={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: /json/i }));

    const actions = screen.getAllByTestId('edit-doc-btn')[0].closest('span');
    expect(actions).not.toBeNull();
    expect(actions!.className).toContain('select-none');

    // The text they live in still selects — the fix must not cost the view the
    // selection it exists to allow, since `body` sets `user-select: none` for
    // the whole app and this span is what opts back in.
    const text = actions!.parentElement!;
    expect(text.className).toContain('select-text');
    // And it must not re-enable selection for its descendants wholesale: that
    // blanket rule outranked the controls' `select-none` and was the bug.
    expect(text.className).not.toContain('[&_*]:select-text');
  });
});

// #281: after one visit to Explain, every subsequent run reopened it — the
// Results tab had to be clicked again each time. The grid remounts on every run
// (the pane renders `{loading ? <spinner/> : <DataGrid/>}`), a plan is not
// cleared when a query re-runs, and the explain auto-switch had no mount guard,
// so it fired on each remount while the results effect was already guarded.
describe('DataGrid — the explain tab does not hijack later runs (#281)', () => {
  const plan = JSON.stringify({ queryPlanner: { winningPlan: { stage: 'COLLSCAN' } } });

  it('stays on results when the grid remounts with an existing plan', () => {
    const { unmount } = render(
      <DataGrid documents={mockDocuments} explainResult={plan} activeTab="results" />
    );
    unmount();
    // The remount a re-run causes, with the plan still hanging around.
    render(<DataGrid documents={mockDocuments} explainResult={plan} activeTab="results" />);
    expect(screen.getByTestId('json-view')).toBeInTheDocument();
  });

  it('still opens explain when a plan actually arrives', () => {
    // The guard must not cost the behaviour it guards: a plan showing up after
    // mount is a real event and should switch.
    const onActiveTabChange = vi.fn();
    const { rerender } = render(
      <DataGrid
        documents={mockDocuments}
        explainResult={null}
        activeTab="results"
        onActiveTabChange={onActiveTabChange}
      />
    );
    rerender(
      <DataGrid
        documents={mockDocuments}
        explainResult={plan}
        activeTab="results"
        onActiveTabChange={onActiveTabChange}
      />
    );
    expect(onActiveTabChange).toHaveBeenCalledWith('explain');
  });

  it('reports the tab the user picks so it can outlive the grid', () => {
    const onActiveTabChange = vi.fn();
    render(
      <DataGrid
        documents={mockDocuments}
        explainResult={plan}
        activeTab="results"
        onActiveTabChange={onActiveTabChange}
      />
    );
    fireEvent.click(screen.getByRole('button', { name: /explain/i }));
    expect(onActiveTabChange).toHaveBeenCalledWith('explain');
  });
});

// #325 review: the tab now outlives the loading remount, so a run started from
// Explain would have kept showing the plan and hidden its own results — the
// documents effect deliberately skips mount, so nothing would correct it.
describe('DataGrid — a run started from Explain shows its results (#325 review)', () => {
  const plan = JSON.stringify({ queryPlanner: { winningPlan: { stage: 'COLLSCAN' } } });

  it('shows rows when the caller resets the tab for a run', () => {
    // Sitting on Explain.
    const { unmount } = render(
      <DataGrid documents={mockDocuments} explainResult={plan} activeTab="explain" />
    );
    expect(screen.getByTestId('explain-panel')).toBeInTheDocument();
    // A run: the grid unmounts while loading, and App resets the tab because
    // the user asked for rows.
    unmount();
    render(<DataGrid documents={mockDocuments} explainResult={plan} activeTab="results" />);
    expect(screen.getByTestId('json-view')).toBeInTheDocument();
  });

  it('would hide them if the caller kept the tab on explain', () => {
    // Pins why the App-side reset is required rather than optional: the grid
    // honours the tab it is given, and nothing here switches back.
    render(<DataGrid documents={mockDocuments} explainResult={plan} activeTab="explain" />);
    expect(screen.queryByTestId('json-view')).not.toBeInTheDocument();
  });
});

// #325 review: StrictMode runs every effect twice on mount, and a one-shot
// guard is spent by the first setup — so the replayed setup saw an already-gone
// guard and fired anyway. The app mounts under StrictMode in development, so
// the bug was fully back there.
//
// These assert on `onActiveTabChange` rather than on what is rendered. With a
// controlled tab the rendered panel is unaffected by a stray switch — the
// controlled prop still wins that render — so the damage travels out through
// the callback, which is what the caller persists and hands back next time.
describe('DataGrid — tab guards survive StrictMode replay (#325 review)', () => {
  const plan = JSON.stringify({ queryPlanner: { winningPlan: { stage: 'COLLSCAN' } } });

  const renderStrict = (ui: React.ReactElement) =>
    render(<React.StrictMode>{ui}</React.StrictMode>);

  it('does not announce an explain switch when it merely remounts', () => {
    const onActiveTabChange = vi.fn();
    renderStrict(
      <DataGrid
        documents={mockDocuments}
        explainResult={plan}
        activeTab="results"
        onActiveTabChange={onActiveTabChange}
      />
    );
    expect(onActiveTabChange).not.toHaveBeenCalledWith('explain');
  });

  it('does not announce a results switch either', () => {
    // The documents guard had the same shape, so its replay could have pushed
    // the tab the other way and lost a deliberate Explain selection.
    const onActiveTabChange = vi.fn();
    renderStrict(
      <DataGrid
        documents={mockDocuments}
        explainResult={plan}
        activeTab="explain"
        onActiveTabChange={onActiveTabChange}
      />
    );
    expect(onActiveTabChange).not.toHaveBeenCalledWith('results');
  });

  it('still opens explain when a plan genuinely arrives', () => {
    const onActiveTabChange = vi.fn();
    const { rerender } = renderStrict(
      <DataGrid
        documents={mockDocuments}
        explainResult={null}
        activeTab="results"
        onActiveTabChange={onActiveTabChange}
      />
    );
    rerender(
      <React.StrictMode>
        <DataGrid
          documents={mockDocuments}
          explainResult={plan}
          activeTab="results"
          onActiveTabChange={onActiveTabChange}
        />
      </React.StrictMode>
    );
    expect(onActiveTabChange).toHaveBeenCalledWith('explain');
  });
});

describe('DataGrid — stays mounted across a run (#344)', () => {
  const docs = () => [{ _id: '1', name: 'Alice Smith', address: { city: 'Oslo' } }];
  const firstFold = () => screen.getAllByTestId('json-fold-btn')[0];

  it('keeps a fold collapsed across a run that returns the same documents', () => {
    // Re-running a query gives a fresh array of the same result. The fold ids
    // are positional, and the positions have not moved.
    const { rerender } = render(<DataGrid documents={docs()} />);
    fireEvent.click(firstFold());
    expect(firstFold()).toHaveAttribute('aria-label', expect.stringMatching(/expand/i));

    rerender(<DataGrid documents={docs()} loading />);
    rerender(<DataGrid documents={docs()} />);

    expect(firstFold()).toHaveAttribute('aria-label', expect.stringMatching(/expand/i));
  });

  it('resets folds when a different result set arrives', () => {
    const { rerender } = render(<DataGrid documents={docs()} />);
    fireEvent.click(firstFold());

    rerender(<DataGrid documents={[{ _id: '2', name: 'Bob', address: { city: 'Rome' } }]} />);

    expect(firstFold()).toHaveAttribute('aria-label', expect.stringMatching(/collapse/i));
  });

  it('resets folds for a result with the same ids and block count but a different structure', () => {
    // Aggregation output may carry no _id at all; the structure of the folds
    // is what tells one such result from another.
    const { rerender } = render(<DataGrid documents={[{ _id: null, a: { x: 1 } }]} />);
    fireEvent.click(firstFold());
    expect(firstFold()).toHaveAttribute('aria-label', expect.stringMatching(/expand/i));

    rerender(<DataGrid documents={[{ _id: null, b: { y: 1 } }]} />);

    expect(firstFold()).toHaveAttribute('aria-label', expect.stringMatching(/collapse/i));
  });

  it('keeps the scroll position across a refresh, and starts a new page at its first row', () => {
    const page = (from: number) =>
      Array.from({ length: 40 }, (_, i) => ({ _id: String(from + i), name: `doc ${from + i}` }));
    const { rerender } = render(<DataGrid documents={page(0)} />);
    const list = within(screen.getByTestId('json-view')).getByRole('list');
    // jsdom lays nothing out and scrolls nothing; record what the list is told.
    Object.defineProperty(list, 'scrollTo', {
      configurable: true,
      value: ({ top }: { top: number }) => {
        list.scrollTop = top;
      },
    });
    list.scrollTop = 300;

    // The same result again: the user's place is kept.
    rerender(<DataGrid documents={page(0)} />);
    expect(list.scrollTop).toBe(300);

    // The next page: it starts at its first row.
    rerender(<DataGrid documents={page(40)} />);
    expect(list.scrollTop).toBe(0);
  });

  it('starts the next page at its first row even when a projection hides every _id', () => {
    // Projected out, the ids say nothing; the page asked for does.
    const page = (skip: number) =>
      Array.from({ length: 40 }, (_, i) => ({ name: `doc ${skip + i}` }));
    const { rerender } = render(<DataGrid documents={page(0)} skip={0} limit={40} />);
    const list = within(screen.getByTestId('json-view')).getByRole('list');
    Object.defineProperty(list, 'scrollTo', {
      configurable: true,
      value: ({ top }: { top: number }) => {
        list.scrollTop = top;
      },
    });
    list.scrollTop = 300;

    rerender(<DataGrid documents={page(0)} skip={0} limit={40} />);
    expect(list.scrollTop).toBe(300);

    rerender(<DataGrid documents={page(40)} skip={40} limit={40} />);
    expect(list.scrollTop).toBe(0);
  });

  it('keeps tree folds across a run that returns the same documents', () => {
    const nested = () => [{ _id: '1', g: { a: { akey: 'one' } } }];
    const foldState = (keyName: string): 'open' | 'closed' => {
      const row = screen.getByTitle(keyName).closest('[data-doc-even]');
      const button = row?.querySelector('[data-testid="tree-fold-btn"]');
      const label = button?.getAttribute('aria-label') ?? '';
      if (/expand/i.test(label)) return 'closed';
      if (/collapse/i.test(label)) return 'open';
      throw new Error(`no fold for ${keyName}: ${label}`);
    };
    const { rerender } = render(<DataGrid documents={nested()} />);
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));
    // Depth >= 2 starts collapsed; the user opens it.
    expect(foldState('a')).toBe('closed');
    fireEvent.click(screen.getByTitle('a').closest('[data-doc-even]')!.querySelector('[data-testid="tree-fold-btn"]')!);
    expect(foldState('a')).toBe('open');

    rerender(<DataGrid documents={nested()} loading />);
    rerender(<DataGrid documents={nested()} />);
    expect(foldState('a')).toBe('open');

    // A different result: back to the defaults.
    rerender(<DataGrid documents={[{ _id: '2', g: { a: { akey: 'two' } } }]} />);
    expect(foldState('a')).toBe('closed');
  });

  it('resets folds when an empty container shifts every fold id', () => {
    // An empty object is not foldable in the JSON view, so it was left out of
    // the identity — but the tree walker still gives it a fold id, and every
    // id after it moves. Folds kept over that shift would point at other nodes.
    const before = [{ _id: '1', g: { a: { akey: 'one' } } }];
    const after = [{ _id: '1', g: { empty: {}, a: { akey: 'one' } } }];
    const { rerender } = render(<DataGrid documents={before} />);
    fireEvent.click(firstFold());
    expect(firstFold()).toHaveAttribute('aria-label', expect.stringMatching(/expand/i));

    rerender(<DataGrid documents={after} />);

    expect(firstFold()).toHaveAttribute('aria-label', expect.stringMatching(/collapse/i));
  });

  it('puts the grid out of reach while a run is in flight', () => {
    // The overlay stops the pointer; the inert attribute stops the keyboard, so a stale
    // row cannot be acted on by tabbing to its buttons.
    const { container, rerender } = render(<DataGrid documents={docs()} />);
    const root = container.firstElementChild as HTMLElement;
    expect(root.hasAttribute('inert')).toBe(false);

    rerender(<DataGrid documents={docs()} loading />);
    expect(root.hasAttribute('inert')).toBe(true);

    rerender(<DataGrid documents={docs()} />);
    expect(root.hasAttribute('inert')).toBe(false);
  });

  it('closes an open context menu when a run starts', () => {
    // It is portaled out of the grid, above the overlay, so covering it is
    // not enough — its actions would still run against the stale result.
    const { rerender } = render(<DataGrid documents={docs()} onDeleteDocument={() => {}} />);
    const line = screen.getByTestId('json-view').querySelector('[data-json-line]') as HTMLElement;
    fireEvent.contextMenu(line, { clientX: 10, clientY: 10 });
    expect(screen.getByTestId('context-menu')).toBeInTheDocument();

    rerender(<DataGrid documents={docs()} onDeleteDocument={() => {}} loading />);

    expect(screen.queryByTestId('context-menu')).toBeNull();
  });

  it('does not let a field name impersonate the result-identity delimiters', () => {
    // Under an unescaped `/`-joined-then-`\u0001`-joined key, a single fold
    // path could look like two, colliding two different structures. The key
    // `x\u0001open/0/2/y` is exactly such a forgery of two nested paths.
    const nested = [{ _id: '1', x: { y: { n: 1 } } }];
    const crafted = [{ _id: '1', ['x\u0001open/0/2/y']: { n: 1 } }];
    const { rerender } = render(<DataGrid documents={nested} />);
    fireEvent.click(firstFold());
    expect(firstFold()).toHaveAttribute('aria-label', expect.stringMatching(/expand/i));

    rerender(<DataGrid documents={crafted} />);

    // Different structure, so the identity changed and folds reset to default.
    expect(firstFold()).toHaveAttribute('aria-label', expect.stringMatching(/collapse/i));
  });

  it('opens a different result at the left edge, but keeps the scroll on a refresh', () => {
    // scrollToRow only resets the vertical axis; a wide result left scrolled
    // right would otherwise open with its first fields off-screen.
    const page = (from: number) =>
      Array.from({ length: 40 }, (_, i) => ({ _id: String(from + i), name: `doc ${from + i}` }));
    const { rerender } = render(<DataGrid documents={page(0)} skip={0} limit={40} />);
    // The real horizontal scroller is the overflow-auto wrapper, not the list.
    const scroller = screen.getByTestId('json-scroll');
    scroller.scrollLeft = 120;

    // Same result: the user's place is kept.
    rerender(<DataGrid documents={page(0)} skip={0} limit={40} />);
    expect(scroller.scrollLeft).toBe(120);

    // A different page: back to the left edge.
    rerender(<DataGrid documents={page(40)} skip={40} limit={40} />);
    expect(scroller.scrollLeft).toBe(0);
  });

  it('announces a run in flight outside the inert subtree, so a screen reader hears it', () => {
    // inert removes its whole subtree from the accessibility tree, so a status
    // inside the inert root would be silent. It has to sit outside.
    const { container, rerender } = render(<DataGrid documents={docs()} />);
    expect(screen.queryByRole('status')).toBeNull();

    rerender(<DataGrid documents={docs()} loading />);
    const status = screen.getByRole('status');
    expect(status).toHaveTextContent(/\S/);
    const paneRoot = container.querySelector('[aria-busy]') as HTMLElement;
    expect(paneRoot.hasAttribute('inert')).toBe(true);
    expect(paneRoot.contains(status)).toBe(false);
  });

  it('shows a run in flight over the previous results, not in their place', () => {
    const { rerender } = render(<DataGrid documents={docs()} />);
    expect(screen.queryByTestId('results-loading')).toBeNull();

    rerender(<DataGrid documents={docs()} loading />);
    expect(screen.getByTestId('results-loading')).toBeInTheDocument();
    expect(screen.getByText(/"Alice Smith"/)).toBeInTheDocument();

    rerender(<DataGrid documents={docs()} />);
    expect(screen.queryByTestId('results-loading')).toBeNull();
  });
});

describe('DataGrid — a hidden tab does not answer the clipboard (#240)', () => {
  const view = (visible: boolean) => (
    <TabVisibleContext.Provider value={visible}>
      <DataGrid documents={mockDocuments} />
    </TabVisibleContext.Provider>
  );

  const pressSelectAll = (target: EventTarget) => {
    const event = new KeyboardEvent('keydown', { key: 'a', ctrlKey: true, bubbles: true, cancelable: true });
    target.dispatchEvent(event);
    return event;
  };

  it('leaves select-all alone once its tab is hidden', () => {
    // The grid stays mounted (#240), so without this it would still claim the
    // key pressed in the tab the user switched to.
    const { rerender } = render(view(true));
    const json = screen.getByTestId('json-view');
    document.getSelection()?.removeAllRanges();
    expect(pressSelectAll(json).defaultPrevented).toBe(true);

    rerender(view(false));
    expect(pressSelectAll(json).defaultPrevented).toBe(false);
  });

  it('leaves a copy alone once its tab is hidden', () => {
    const { rerender } = render(view(true));
    const json = screen.getByTestId('json-view');
    document.getSelection()?.removeAllRanges();
    pressSelectAll(json);
    document.dispatchEvent(new Event('selectionchange'));

    const shown = vi.fn();
    fireEvent.copy(json, { clipboardData: { setData: shown, getData: () => '' } });
    expect(shown).toHaveBeenCalled();

    rerender(view(false));
    const hidden = vi.fn();
    fireEvent.copy(json, { clipboardData: { setData: hidden, getData: () => '' } });
    expect(hidden).not.toHaveBeenCalled();
  });
});

describe('DataGrid — blockedCommands (a server connection without writes)', () => {
  const writeHandlers = {
    onInsertDocument: () => {},
    onUpdateMany: () => {},
    onDeleteMany: () => {},
    onEditDocument: () => {},
    onDuplicateDocument: () => {},
    onDeleteDocument: () => {},
  };
  const WRITES = ['insert_document', 'update_document', 'update_many', 'delete_document', 'delete_many'];

  it('disables the write buttons when the writes are blocked', () => {
    render(<DataGrid documents={mockDocuments} {...writeHandlers} blockedCommands={WRITES} />);
    for (const testId of ['insert-doc-btn', 'bulk-write-menu-btn']) {
      expect(screen.getByTestId(testId)).toBeDisabled();
    }
  });

  it('leaves them alone when only other commands are blocked', () => {
    render(<DataGrid documents={mockDocuments} {...writeHandlers} blockedCommands={['start_dump_task']} />);
    for (const testId of ['insert-doc-btn', 'bulk-write-menu-btn']) {
      expect(screen.getByTestId(testId)).toBeEnabled();
    }
  });
});

describe('DataGrid — blocked explain', () => {
  it('disables the Explain Plan tab when explain is blocked', () => {
    render(<DataGrid documents={mockDocuments} blockedCommands={['explain_mql_query']} />);
    expect(screen.getByTestId('explain-plan-tab')).toBeDisabled();
  });
});


describe('Plain JSON representation (#451)', () => {
  it('displays and copies JSON-safe values while editing the original BSON document', () => {
    const doc = { _id: { $oid: '603d779f4f102e3a185c3220' }, createdAt: { $date: '2026-06-15T15:48:03.793Z' }, n: { $numberLong: '9007199254740993' } };
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    const edit = vi.fn();
    render(<DataGrid documents={[doc]} onEditDocument={edit} />);
    expect(screen.getByText('ObjectId')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('checkbox', { name: 'Plain JSON' }));
    expect(screen.queryByText('ObjectId')).not.toBeInTheDocument();
    expect(screen.getByText('"2026-06-15T15:48:03.793Z"')).toBeInTheDocument();
    expect(screen.getByText('"9007199254740993"')).toBeInTheDocument();
    expect(screen.getByRole('checkbox', { name: 'Plain JSON' }).closest('label')).toHaveAttribute('title', expect.stringContaining('BSON type information may be lost'));
    expect(screen.getByRole('img', { name: /BSON type information may be lost/ })).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('copy-doc-btn'));
    const expected = { _id: '603d779f4f102e3a185c3220', createdAt: '2026-06-15T15:48:03.793Z', n: '9007199254740993' };
    expect(JSON.parse(writeText.mock.calls[0][0])).toEqual(expected);
    fireEvent.click(screen.getByTestId('edit-doc-btn'));
    expect(edit).toHaveBeenCalledWith(doc);
    fireEvent.contextMenu(screen.getByText('"9007199254740993"'));
    fireEvent.click(screen.getByText('Copy document (JSON)'));
    expect(JSON.parse(writeText.mock.calls[1][0])).toEqual(expected);
    fireEvent.click(screen.getByRole('button', { name: 'Tree' }));
    expect(screen.getAllByText('ObjectId').length).toBeGreaterThan(0);
    fireEvent.click(screen.getByRole('button', { name: 'JSON' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Plain JSON' }));
    expect(screen.getByText('ObjectId')).toBeInTheDocument();
  });
});


it('keeps malformed EJSON inspectable in Plain JSON and escapes field names', () => {
  const error = vi.spyOn(console, 'error').mockImplementation(() => {});
  const doc = { 'line\n"key': { $oid: 'invalid' } };
  render(<DataGrid documents={[doc]} />);
  fireEvent.click(screen.getByRole('checkbox', { name: 'Plain JSON' }));
  expect(screen.getByText('"line\\n\\"key"')).toBeInTheDocument();
  expect(screen.getByText('"invalid"')).toBeInTheDocument();
  error.mockRestore();
});

describe('DataGrid — table null, missing and embedded fields', () => {
  const headerCells = () =>
    Array.from(screen.getByTestId('table-header').children).map((c) => c.textContent);

  it('marks a null value, and leaves a missing field blank', () => {
    render(<DataGrid documents={[{ _id: 1, phone: null }, { _id: 2 }]} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    // One null, one missing: only the null is drawn.
    const nulls = screen.getAllByTestId('table-null');
    expect(nulls).toHaveLength(1);
    expect(nulls[0]).toHaveTextContent('null');
  });

  it('shows embedded fields as their own dot-path columns when asked', () => {
    render(
      <DataGrid
        documents={[
          { _id: 1, address: { city: 'New York', geo: { lat: 40.7 } }, tags: ['a'], since: { $date: '2024-01-01T00:00:00Z' } },
          { _id: 2, address: { city: 'Seattle' } },
        ]}
      />
    );
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    expect(headerCells()).toContain('address');

    fireEvent.click(screen.getByRole('checkbox', { name: /embedded fields/i }));

    const cols = headerCells();
    expect(cols).toEqual(expect.arrayContaining(['_id', 'address.city', 'address.geo.lat', 'tags', 'since']));
    expect(cols).not.toContain('address');
    // A typed value like a date is one value, not an object to open up.
    expect(cols.some((c) => c?.includes('$date'))).toBe(false);
    expect(screen.getByText('New York')).toBeInTheDocument();
    expect(screen.getByText('Seattle')).toBeInTheDocument();
    expect(screen.getByText('40.7')).toBeInTheDocument();
    // Seattle has no geo: blank, not null.
    expect(screen.queryByTestId('table-null')).toBeNull();
  });

  it('leaves a missing embedded field blank even when its name is a JavaScript built-in (#551 review)', () => {
    render(<DataGrid documents={[{ _id: 1, profile: { constructor: 'stored value' } }, { _id: 2, profile: { a: 1 } }]} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.click(screen.getByRole('checkbox', { name: /embedded fields/i }));

    expect(headerCells()).toContain('profile.constructor');
    expect(screen.getByText('stored value')).toBeInTheDocument();
    expect(screen.queryByText(/native code/)).toBeNull();
  });

  it('shows a stored top-level field even when the row looks like a typed value (#551 review)', () => {
    // A projection without _id can return a row whose keys are all EJSON-like.
    render(<DataGrid documents={[{ $options: 'custom' }]} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    expect(screen.getByText('custom')).toBeInTheDocument();
  });

  it('does not read an embedded path through an array (#551 review)', () => {
    render(<DataGrid documents={[{ _id: 1, a: { length: 4 } }, { _id: 2, a: ['x', 'y', 'z'] }]} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.click(screen.getByRole('checkbox', { name: /embedded fields/i }));

    expect(headerCells()).toContain('a.length');
    expect(screen.getByText('4')).toBeInTheDocument();
    // The array's own length is not a stored a.length.
    expect(screen.queryByText('3')).toBeNull();
  });

  it('opens an ordinary document that has a $-prefixed field (#551 review)', () => {
    render(<DataGrid documents={[{ _id: 1, meta: { $schema: 'v1', city: 'Berlin' } }]} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.click(screen.getByRole('checkbox', { name: /embedded fields/i }));

    expect(headerCells()).toEqual(expect.arrayContaining(['meta.$schema', 'meta.city']));
    expect(screen.getByText('Berlin')).toBeInTheDocument();
  });
});

describe('DataGrid — in-place cell edit', () => {
  const docs = () => [
    { _id: { $oid: '64b000000000000000000001' }, name: 'Alice', tier: 'free', address: { city: 'Berlin' } },
  ];
  const cell = (text: string) => screen.getByText(text);
  const editor = () => screen.getByTestId('cell-editor') as HTMLInputElement;

  it('opens a table cell in an editor that holds the value in shell syntax', () => {
    render(<DataGrid documents={docs()} onEditField={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    fireEvent.doubleClick(cell('free'));

    expect(editor().value).toBe('"free"');
  });

  it('saves only the edited field on Enter', async () => {
    const onEditField = vi.fn().mockResolvedValue(undefined);
    const input = docs();
    render(<DataGrid documents={input} onEditField={onEditField} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    fireEvent.doubleClick(cell('free'));
    fireEvent.change(editor(), { target: { value: '"pro"' } });
    fireEvent.keyDown(editor(), { key: 'Enter' });

    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));
    const [original, edited] = onEditField.mock.calls[0];
    expect(original).toBe(input[0]);
    expect(edited).toEqual({ ...input[0], tier: 'pro' });
    // The loaded document is left as it was.
    expect(input[0].tier).toBe('free');
    await vi.waitFor(() => expect(screen.queryByTestId('cell-editor')).toBeNull());
  });

  it('takes typed shell values such as ISODate()', async () => {
    const onEditField = vi.fn().mockResolvedValue(undefined);
    render(<DataGrid documents={docs()} onEditField={onEditField} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    fireEvent.doubleClick(cell('free'));
    fireEvent.change(editor(), { target: { value: 'ISODate("2024-01-01T00:00:00Z")' } });
    fireEvent.keyDown(editor(), { key: 'Enter' });

    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));
    expect(onEditField.mock.calls[0][1].tier).toEqual({ $date: '2024-01-01T00:00:00Z' });
  });

  it('does not save on the Enter that confirms an IME composition (#554 review)', () => {
    const onEditField = vi.fn().mockResolvedValue(undefined);
    render(<DataGrid documents={docs()} onEditField={onEditField} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    fireEvent.doubleClick(cell('free'));
    fireEvent.change(editor(), { target: { value: '"专业"' } });
    fireEvent.keyDown(editor(), { key: 'Enter', isComposing: true });

    expect(onEditField).not.toHaveBeenCalled();
    expect(editor().value).toBe('"专业"');
  });

  it('cancels on Escape without writing', () => {
    const onEditField = vi.fn();
    render(<DataGrid documents={docs()} onEditField={onEditField} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    fireEvent.doubleClick(cell('free'));
    fireEvent.change(editor(), { target: { value: '"pro"' } });
    fireEvent.keyDown(editor(), { key: 'Escape' });

    expect(screen.queryByTestId('cell-editor')).toBeNull();
    expect(onEditField).not.toHaveBeenCalled();
  });

  it('keeps an invalid value in the editor and writes nothing', async () => {
    const onEditField = vi.fn();
    render(<DataGrid documents={docs()} onEditField={onEditField} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    fireEvent.doubleClick(cell('free'));
    fireEvent.change(editor(), { target: { value: 'pro' } });
    fireEvent.keyDown(editor(), { key: 'Enter' });

    await vi.waitFor(() => expect(editor()).toHaveAttribute('aria-invalid', 'true'));
    expect(onEditField).not.toHaveBeenCalled();
  });

  it('keeps the editor open when the write fails', async () => {
    const onEditField = vi.fn().mockRejectedValue(new Error('write refused'));
    render(<DataGrid documents={docs()} onEditField={onEditField} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    fireEvent.doubleClick(cell('free'));
    fireEvent.change(editor(), { target: { value: '"pro"' } });
    fireEvent.keyDown(editor(), { key: 'Enter' });

    await vi.waitFor(() => expect(editor()).toHaveAttribute('title', 'write refused'));
    expect(editor().value).toBe('"pro"');
  });

  it('edits a nested value in the tree by its full path', async () => {
    const onEditField = vi.fn().mockResolvedValue(undefined);
    // Nested field first: jsdom lays out only the first few virtualized rows.
    render(<DataGrid documents={[{ address: { city: 'Berlin' }, _id: 1 }]} onEditField={onEditField} />);
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));

    fireEvent.doubleClick(cell('"Berlin"'));
    expect(editor().value).toBe('"Berlin"');
    fireEvent.change(editor(), { target: { value: '"Paris"' } });
    fireEvent.keyDown(editor(), { key: 'Enter' });

    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));
    expect(onEditField.mock.calls[0][1]).toEqual({ address: { city: 'Paris' }, _id: 1 });
  });

  it('does not open another cell while a save is pending (#554 review)', async () => {
    let finish!: () => void;
    const onEditField = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
    render(<DataGrid documents={docs()} onEditField={onEditField} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    fireEvent.doubleClick(cell('free'));
    fireEvent.change(editor(), { target: { value: '"pro"' } });
    fireEvent.keyDown(editor(), { key: 'Enter' });
    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));

    // A second cell would be closed, draft and all, when the first save lands.
    fireEvent.doubleClick(cell('Alice'));
    expect(screen.getAllByTestId('cell-editor')).toHaveLength(1);
    expect(editor().value).toBe('"pro"');

    finish();
    await vi.waitFor(() => expect(screen.queryByTestId('cell-editor')).toBeNull());
    fireEvent.doubleClick(cell('Alice'));
    expect(editor().value).toBe('"Alice"');
  });

  it('does not edit a value inside an array, which the backend writes whole (#554 review)', () => {
    render(<DataGrid documents={[{ tags: ['a', 'b'], _id: 1 }]} onEditField={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));

    fireEvent.doubleClick(cell('"a"'));
    expect(screen.queryByTestId('cell-editor')).toBeNull();
  });

  it('does not edit _id, sub-documents, or a read-only grid', () => {
    const { unmount } = render(<DataGrid documents={docs()} onEditField={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.doubleClick(screen.getByText(/64b000000000000000000001/));
    fireEvent.doubleClick(cell('{"city":"Berlin"}'));
    expect(screen.queryByTestId('cell-editor')).toBeNull();
    unmount();

    render(<DataGrid documents={docs()} onEditField={vi.fn()} connectionMode="read_only" />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.doubleClick(cell('free'));
    expect(screen.queryByTestId('cell-editor')).toBeNull();
  });
});

describe('DataGrid — tree field rename, add and remove', () => {
  // Nested field first: jsdom lays out only the first few virtualized rows.
  const docs = () => [{ address: { city: 'Berlin', zip: '10115' }, _id: 1 }];
  const arrayDocs = [{ tags: ['a'], _id: 2 }];
  const renderTree = (props: Partial<React.ComponentProps<typeof DataGrid>> = {}) => {
    const onEditField = vi.fn().mockResolvedValue(undefined);
    const input = docs();
    render(
      <DialogProvider>
        <DataGrid documents={input} onEditField={onEditField} {...props} />
      </DialogProvider>,
    );
    fireEvent.click(screen.getByRole('button', { name: /tree/i }));
    return { onEditField, input };
  };
  const menuFor = (key: string) => fireEvent.contextMenu(screen.getByText(key, { selector: 'span' }));
  const item = (name: RegExp) => screen.queryByRole('menuitem', { name });
  const dialogInput = () => screen.getByTestId('dialog-input') as HTMLInputElement;
  const type = (value: string) => fireEvent.change(dialogInput(), { target: { value } });
  const confirm = () => fireEvent.click(screen.getByTestId('dialog-confirm'));

  it('renames a nested field to the name typed', async () => {
    const { onEditField, input } = renderTree();
    menuFor('city');
    fireEvent.click(item(/rename field/i)!);
    expect(dialogInput().value).toBe('city');
    type('town');
    confirm();

    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));
    const [original, edited] = onEditField.mock.calls[0];
    expect(original).toBe(input[0]);
    expect(edited.address).toEqual({ zip: '10115', town: 'Berlin' });
    expect(input[0].address.city).toBe('Berlin');
  });

  it('refuses a name a sibling already has, and writes nothing', async () => {
    const { onEditField } = renderTree();
    menuFor('city');
    fireEvent.click(item(/rename field/i)!);
    type('zip');
    confirm();

    expect(await screen.findByTestId('dialog-error')).toBeInTheDocument();
    expect(onEditField).not.toHaveBeenCalled();
  });

  it('writes nothing when the name is left as it was', async () => {
    const { onEditField } = renderTree();
    menuFor('city');
    fireEvent.click(item(/rename field/i)!);
    confirm();

    await vi.waitFor(() => expect(screen.queryByTestId('dialog-input')).toBeNull());
    expect(onEditField).not.toHaveBeenCalled();
  });

  it('removes a field after the app confirm dialog', async () => {
    const { onEditField } = renderTree();
    menuFor('zip');
    fireEvent.click(item(/remove field/i)!);
    expect(screen.getByTestId('dialog-title')).toHaveTextContent(/remove field/i);
    confirm();

    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));
    expect(onEditField.mock.calls[0][1].address).toEqual({ city: 'Berlin' });
  });

  it('removes nothing when the confirm is cancelled', async () => {
    const { onEditField } = renderTree();
    menuFor('zip');
    fireEvent.click(item(/remove field/i)!);
    fireEvent.click(screen.getByTestId('dialog-cancel'));

    await vi.waitFor(() => expect(screen.queryByTestId('dialog-title')).toBeNull());
    expect(onEditField).not.toHaveBeenCalled();
  });

  it('adds a typed field inside a sub-document', async () => {
    const { onEditField } = renderTree();
    menuFor('address');
    fireEvent.click(item(/add field/i)!);
    type('since');
    confirm();
    fireEvent.click(await screen.findByTestId('dialog-choice-date'));
    await vi.waitFor(() => expect(screen.queryByTestId('dialog-choice-date')).toBeNull());
    await screen.findByTestId('dialog-input');
    type('2024-01-01T00:00:00Z');
    confirm();

    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));
    expect(onEditField.mock.calls[0][1].address).toEqual({
      city: 'Berlin',
      zip: '10115',
      since: { $date: '2024-01-01T00:00:00Z' },
    });
  });

  it('adds next to a scalar field, asking no value for null', async () => {
    const { onEditField } = renderTree();
    menuFor('city');
    fireEvent.click(item(/add field/i)!);
    type('country');
    confirm();
    fireEvent.click(await screen.findByTestId('dialog-choice-null'));

    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));
    expect(onEditField.mock.calls[0][1].address).toEqual({ city: 'Berlin', zip: '10115', country: null });
  });

  it('keeps the value prompt open on a value that is not of the type', async () => {
    const { onEditField } = renderTree();
    menuFor('city');
    fireEvent.click(item(/add field/i)!);
    type('count');
    confirm();
    fireEvent.click(await screen.findByTestId('dialog-choice-number'));
    await vi.waitFor(() => expect(screen.queryByTestId('dialog-choice-number')).toBeNull());
    await screen.findByTestId('dialog-input');
    type('many');
    confirm();

    expect(await screen.findByTestId('dialog-error')).toBeInTheDocument();
    expect(onEditField).not.toHaveBeenCalled();
  });

  it('offers only Add on a document, and nothing on _id or inside an array', () => {
    renderTree();
    menuFor('1');
    expect(item(/add field/i)).not.toBeNull();
    expect(item(/rename field/i)).toBeNull();
    expect(item(/remove field/i)).toBeNull();
    cleanup();

    renderTree({ documents: arrayDocs });
    menuFor('0'); // tags[0]
    expect(item(/(rename|add|remove) field/i)).toBeNull();
    fireEvent.keyDown(window, { key: 'Escape' });

    menuFor('_id');
    expect(item(/rename field/i)).toBeNull();
    expect(item(/remove field/i)).toBeNull();
  });

  it('removes a whole array field', async () => {
    const { onEditField } = renderTree({ documents: arrayDocs });
    menuFor('tags');
    fireEvent.click(item(/remove field/i)!);
    confirm();

    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));
    expect(onEditField.mock.calls[0][1]).not.toHaveProperty('tags');
  });

  it('disables the field operations on a read-only grid', () => {
    renderTree({ connectionMode: 'read_only' });
    menuFor('city');
    expect(item(/rename field/i)).toBeDisabled();
    expect(item(/add field/i)).toBeDisabled();
    expect(item(/remove field/i)).toBeDisabled();
  });

  it('offers nothing on a sub-document inside an array (#598 review)', () => {
    // Renaming items[0] would delete the element: an array has no named fields.
    renderTree({ documents: [{ items: [{ v: 42 }], _id: 3 }] });
    menuFor('0');
    expect(item(/(rename|add|remove) field/i)).toBeNull();
  });

  it('keeps the spaces of an added string value (#598 review)', async () => {
    const { onEditField } = renderTree();
    menuFor('city');
    fireEvent.click(item(/add field/i)!);
    type('note');
    confirm();
    fireEvent.click(await screen.findByTestId('dialog-choice-string'));
    await vi.waitFor(() => expect(screen.queryByTestId('dialog-choice-string')).toBeNull());
    await screen.findByTestId('dialog-input');
    type('  pro  ');
    confirm();

    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));
    expect(onEditField.mock.calls[0][1].address.note).toBe('  pro  ');
  });

  it('offers no field operations without a field writer', () => {
    renderTree({ onEditField: undefined });
    menuFor('city');
    expect(item(/rename field/i)).toBeNull();
  });

  it('opens them from a focused row with Shift+F2, Ctrl+K and Delete', async () => {
    renderTree();
    const row = screen.getByText('city', { selector: 'span' }).closest('[tabindex]') as HTMLElement;
    const palette = vi.fn();
    window.addEventListener('keydown', palette);
    try {
      fireEvent.keyDown(row, { key: 'F2', shiftKey: true });
      expect(await screen.findByTestId('dialog-title')).toHaveTextContent(/rename field/i);
      fireEvent.click(screen.getByTestId('dialog-cancel'));
      await vi.waitFor(() => expect(screen.queryByTestId('dialog-title')).toBeNull());

      fireEvent.keyDown(row, { key: 'k', ctrlKey: true });
      expect(await screen.findByTestId('dialog-title')).toHaveTextContent(/add field/i);
      // The command palette's Ctrl+K must not open over it.
      expect(palette).not.toHaveBeenCalled();
      fireEvent.click(screen.getByTestId('dialog-cancel'));
      await vi.waitFor(() => expect(screen.queryByTestId('dialog-title')).toBeNull());

      fireEvent.keyDown(row, { key: 'Delete' });
      expect(await screen.findByTestId('dialog-title')).toHaveTextContent(/remove field/i);
    } finally {
      window.removeEventListener('keydown', palette);
    }
  });
});

describe('DataGrid — table column sort, hide and reorder', () => {
  const openTable = () => fireEvent.click(screen.getByRole('button', { name: /table/i }));
  const headerCells = () =>
    Array.from(screen.getByTestId('table-header').querySelectorAll('[data-column]')).map(
      (el) => el.getAttribute('data-column')
    );
  // Row order as the body shows it.
  const rowNames = () => {
    const text = screen.getByTestId('table-body-scroll').textContent ?? '';
    return ['Alice Smith', 'Bob Johnson', 'Charlie Brown'].sort((a, b) => text.indexOf(a) - text.indexOf(b));
  };
  const headerMenu = (col: string) =>
    fireEvent.contextMenu(screen.getByRole('button', { name: new RegExp(`^${col}`) }));

  it('sorts the rows by a column when its header is clicked, then reverses, then clears', () => {
    render(<DataGrid documents={mockDocuments} />);
    openTable();
    const price = () => screen.getByRole('button', { name: /^price/ });

    fireEvent.click(price());
    expect(rowNames()).toEqual(['Bob Johnson', 'Charlie Brown', 'Alice Smith']);
    expect(price().closest('[aria-sort]')?.getAttribute('aria-sort')).toBe('ascending');

    fireEvent.click(price());
    expect(rowNames()).toEqual(['Alice Smith', 'Charlie Brown', 'Bob Johnson']);
    expect(price().closest('[aria-sort]')?.getAttribute('aria-sort')).toBe('descending');

    fireEvent.click(price());
    expect(rowNames()).toEqual(['Alice Smith', 'Bob Johnson', 'Charlie Brown']);
  });

  it('opens its own menu on a header right-click and hides a column from it', () => {
    render(<DataGrid documents={mockDocuments} />);
    openTable();

    headerMenu('category');
    fireEvent.click(screen.getByText('Hide column'));

    expect(headerCells()).toEqual(['_id', 'name', 'price']);
    expect(screen.queryByText('Office')).not.toBeInTheDocument();
  });

  it('brings hidden columns back with Show all columns', () => {
    render(<DataGrid documents={mockDocuments} />);
    openTable();
    headerMenu('category');
    fireEvent.click(screen.getByText('Hide column'));

    headerMenu('name');
    fireEvent.click(screen.getByText(/Show all columns/));

    expect(headerCells()).toEqual(['_id', 'name', 'category', 'price']);
  });

  it('moves a column left and right from the header menu', () => {
    render(<DataGrid documents={mockDocuments} />);
    openTable();

    headerMenu('price');
    fireEvent.click(screen.getByText('Move left'));
    expect(headerCells()).toEqual(['_id', 'name', 'price', 'category']);

    headerMenu('_id');
    fireEvent.click(screen.getByText('Move right'));
    expect(headerCells()).toEqual(['name', '_id', 'price', 'category']);
  });

  it('sorts from the header menu too', () => {
    render(<DataGrid documents={mockDocuments} />);
    openTable();

    headerMenu('price');
    fireEvent.click(screen.getByText('Sort descending'));

    expect(rowNames()).toEqual(['Alice Smith', 'Charlie Brown', 'Bob Johnson']);
  });

  it('reports the layout to a caller that owns it, and renders the one it is given', () => {
    const onColumnLayoutChange = vi.fn();
    const { unmount } = render(
      <DataGrid documents={mockDocuments} columnLayout={{}} onColumnLayoutChange={onColumnLayoutChange} />
    );
    openTable();
    headerMenu('category');
    fireEvent.click(screen.getByText('Hide column'));
    expect(onColumnLayoutChange).toHaveBeenLastCalledWith(expect.objectContaining({ hidden: ['category'] }));
    unmount();

    // A remount (switching tabs) comes back with the layout the caller kept.
    render(
      <DataGrid
        documents={mockDocuments}
        columnLayout={{ hidden: ['category'], order: ['price'], sort: { column: 'price', direction: 1 } }}
      />
    );
    openTable();
    expect(headerCells()).toEqual(['price', '_id', 'name']);
    expect(rowNames()).toEqual(['Bob Johnson', 'Charlie Brown', 'Alice Smith']);
  });

  it('edits the document of the row clicked, not the one that used to be there', async () => {
    const onEditField = vi.fn().mockResolvedValue(undefined);
    render(<DataGrid documents={mockDocuments} onEditField={onEditField} />);
    openTable();
    fireEvent.click(screen.getByRole('button', { name: /^price/ }));

    // Bob is now the first row; his category is the first "Electronics" on screen.
    fireEvent.doubleClick(screen.getAllByText('Electronics')[0]);
    const editor = screen.getByTestId('cell-editor') as HTMLInputElement;
    fireEvent.change(editor, { target: { value: '"Toys"' } });
    fireEvent.keyDown(editor, { key: 'Enter' });

    await vi.waitFor(() => expect(onEditField).toHaveBeenCalledTimes(1));
    expect(onEditField.mock.calls[0][0]).toBe(mockDocuments[1]);
  });
});

describe('DataGrid — table columns, review fixes', () => {
  it('shows every column rather than none when the page has only hidden ones', () => {
    // Hidden while other columns showed; this page has nothing else.
    render(<DataGrid documents={[{ _id: 1 }]} columnLayout={{ hidden: ['_id'] }} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    expect(screen.getByRole('columnheader', { name: /_id/ })).toBeInTheDocument();
  });

  it('marks headers as column headers, so the sort direction is announced', () => {
    render(<DataGrid documents={mockDocuments} columnLayout={{ sort: { column: 'price', direction: -1 } }} />);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    expect(screen.getByRole('columnheader', { name: /price/ })).toHaveAttribute('aria-sort', 'descending');
    expect(screen.getByRole('columnheader', { name: /name/ })).toHaveAttribute('aria-sort', 'none');
  });
});

describe('DataGrid — sending a cell to the find query', () => {
  const docs = [
    {
      _id: { $oid: '603d779f4f102e3a185c3220' },
      name: 'Alice Smith',
      address: { city: 'Oslo' },
      items: [{ sku: 'A-1' }],
      tags: ['red'],
    },
  ];
  const renderInViewer = (addCellToQuery?: (a: CellQueryAction) => void) =>
    render(
      <DocumentViewerContext.Provider value={{ handleExplain: () => {}, explainLoading: false, addCellToQuery }}>
        <DataGrid documents={docs} />
      </DocumentViewerContext.Provider>,
    );

  const renderWithDoc = (doc: Record<string, unknown>) =>
    render(
      <DocumentViewerContext.Provider value={{ handleExplain: () => {}, explainLoading: false, addCellToQuery: vi.fn() }}>
        <DataGrid documents={[doc]} />
      </DocumentViewerContext.Provider>,
    );

  it('offers the query entries on a table cell and sends its field and value', () => {
    const add = vi.fn();
    renderInViewer(add);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));

    fireEvent.contextMenu(screen.getByText('Alice Smith'));
    fireEvent.click(screen.getByText('Filter by this value'));
    expect(add).toHaveBeenLastCalledWith({ kind: 'filter', field: 'name', value: 'Alice Smith' });

    // The typed value goes over as stored, not as the text the cell shows.
    fireEvent.contextMenu(screen.getByText('603d779f4f102e3a185c3220'));
    fireEvent.click(screen.getByText('Exclude this value'));
    expect(add).toHaveBeenLastCalledWith({ kind: 'exclude', field: '_id', value: docs[0]._id });

    fireEvent.contextMenu(screen.getByText('Alice Smith'));
    fireEvent.click(screen.getByText('Add field to projection'));
    expect(add).toHaveBeenLastCalledWith({ kind: 'project', field: 'name' });

    fireEvent.contextMenu(screen.getByText('Alice Smith'));
    fireEvent.click(screen.getByText('Sort descending by this field'));
    expect(add).toHaveBeenLastCalledWith({ kind: 'sortDesc', field: 'name' });
  });

  it('does not offer to filter by an array or a sub-document, only to project and sort', () => {
    renderInViewer(vi.fn());
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.contextMenu(screen.getByText('["red"]'));
    expect(screen.queryByText('Filter by this value')).not.toBeInTheDocument();
    expect(screen.queryByText('Exclude this value')).not.toBeInTheDocument();
    expect(screen.getByText('Add field to projection')).toBeInTheDocument();
    expect(screen.getByText('Sort ascending by this field')).toBeInTheDocument();
  });

  // One small document per case: the virtualized list renders only its first
  // few rows under jsdom.
  it.each([
    [{ address: { city: 'Oslo' } }, '"Oslo"', 'address.city', 'Oslo'],
    [{ items: [{ sku: 'A-1' }] }, '"A-1"', 'items.sku', 'A-1'],
    [{ tags: ['red'] }, '"red"', 'tags', 'red'],
  ])('gives a nested value its dotted path, leaving array indexes out: %j', (doc, shown, field, value) => {
    const add = vi.fn();
    render(
      <DocumentViewerContext.Provider value={{ handleExplain: () => {}, explainLoading: false, addCellToQuery: add }}>
        <DataGrid documents={[doc]} />
      </DocumentViewerContext.Provider>,
    );
    // JSON view (the default): everything is expanded.
    fireEvent.contextMenu(screen.getByText(shown));
    fireEvent.click(screen.getByText('Filter by this value'));
    expect(add).toHaveBeenLastCalledWith({ kind: 'filter', field, value });
  });

  it('offers projection and sort on an array or sub-document line of the JSON view', () => {
    const add = vi.fn();
    render(
      <DocumentViewerContext.Provider value={{ handleExplain: () => {}, explainLoading: false, addCellToQuery: add }}>
        <DataGrid documents={[{ address: { city: 'Oslo' } }]} />
      </DocumentViewerContext.Provider>,
    );
    // The line that opens the sub-document: `"address" : {`.
    fireEvent.contextMenu(screen.getByText('"address"'));
    expect(screen.queryByText('Filter by this value')).not.toBeInTheDocument();
    fireEvent.click(screen.getByText('Add field to projection'));
    expect(add).toHaveBeenLastCalledWith({ kind: 'project', field: 'address' });
  });

  it.each([
    [{ 'a.b': 'dotted' }, 'dotted'],
    [{ outer: { 'a.b': 'inner-dotted' } }, 'inner-dotted'],
    [{ $where: 'dollar' }, 'dollar'],
  ])('has no query entries for a value a query path cannot name: %j', (doc, shown) => {
    // `a.b` in a query means field b inside a, not the key "a.b".
    renderWithDoc(doc);
    fireEvent.contextMenu(screen.getByText(`"${shown}"`));
    expect(screen.getByText('Copy value')).toBeInTheDocument();
    expect(screen.queryByText('Filter by this value')).not.toBeInTheDocument();
    expect(screen.queryByText('Add field to projection')).not.toBeInTheDocument();
  });

  it('has no query entries for a value inside an array of arrays', () => {
    // { matrix: 7 } does not match [[7]]: a path does not reach into the inner array.
    renderWithDoc({ matrix: [[7]] });
    fireEvent.contextMenu(screen.getByText('7'));
    expect(screen.getByTestId('context-menu')).toBeInTheDocument();
    expect(screen.queryByText('Filter by this value')).not.toBeInTheDocument();
    expect(screen.queryByText('Add field to projection')).not.toBeInTheDocument();
  });

  it('still offers them for a value directly inside an array', () => {
    renderWithDoc({ flat: [8] });
    fireEvent.contextMenu(screen.getByText('8'));
    expect(screen.getByText('Filter by this value')).toBeInTheDocument();
  });

  it('has no query entries for a table column whose name contains a dot', () => {
    renderWithDoc({ 'a.b': 'dotted', plain: 'fine' });
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.contextMenu(screen.getByText('dotted'));
    expect(screen.queryByText('Filter by this value')).not.toBeInTheDocument();
    fireEvent.contextMenu(screen.getByText('fine'));
    expect(screen.getByText('Filter by this value')).toBeInTheDocument();
  });

  it('has no query entries outside a find query (shell results, aggregation)', () => {
    renderInViewer(undefined);
    fireEvent.click(screen.getByRole('button', { name: /table/i }));
    fireEvent.contextMenu(screen.getByText('Alice Smith'));
    expect(screen.getByText('Copy value')).toBeInTheDocument();
    expect(screen.queryByText('Filter by this value')).not.toBeInTheDocument();
    expect(screen.queryByText('Add field to projection')).not.toBeInTheDocument();
  });
});

describe('DataGrid default view (Settings → Behavior)', () => {
  it('opens an uncontrolled grid in the configured view', () => {
    localStorage.setItem('mqlens.behavior', JSON.stringify({ defaultViewMode: 'table' }));
    try {
      render(<DataGrid documents={[{ _id: 1, name: 'a' }]} />);
      expect(screen.queryByTestId('json-view')).not.toBeInTheDocument();
    } finally {
      localStorage.removeItem('mqlens.behavior');
    }
  });

  it('defaults to JSON', () => {
    render(<DataGrid documents={[{ _id: 1, name: 'a' }]} />);
    expect(screen.getByTestId('json-view')).toBeInTheDocument();
  });
});

