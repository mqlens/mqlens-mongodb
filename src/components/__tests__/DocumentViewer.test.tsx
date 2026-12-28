import { describe, it, expect, vi, beforeEach } from 'vitest';
import React, { type ReactElement } from 'react';
import { render as rtlRender, screen, fireEvent, waitFor, act, within } from '@testing-library/react';
import { DocumentViewer, DocumentViewerContext, builderStateToQuery, type CellQueryAction } from '../DocumentViewer';
import { parseQueryObject } from '@/lib/shellDoc';
import { DialogProvider } from '../dialogs/DialogProvider';
import { pickStageOperator, stageOperatorPicker } from '@/test/pipeline';
import { recordHistory } from '@/lib/queryStore';

const render = (ui: ReactElement) => rtlRender(<DialogProvider>{ui}</DialogProvider>);

const mockInvoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: any[]) => mockInvoke(...args),
}));

// Monaco does not render a usable DOM under jsdom. The aggregation stage editor
// (QueryEditor) wraps @monaco-editor/react, so mock it with a plain <textarea>
// that round-trips value/onChange — this keeps the existing stage tests, which
// drive `pipeline-stage-N textarea`, working against the real component shape.
const mockOpenUrl = vi.fn();
vi.mock('@tauri-apps/plugin-opener', () => ({
  openUrl: (...args: any[]) => mockOpenUrl(...args),
}));

vi.mock('@monaco-editor/react', () => ({
  // QueryEditor hands the library only `defaultValue` (it writes later values
  // into the model itself), so show whichever one the editor was given.
  default: ({ value, defaultValue, onChange, wrapperProps }: { value?: string; defaultValue?: string; onChange?: (v: string) => void; wrapperProps?: Record<string, unknown> }) => (
    <textarea
      data-testid={wrapperProps?.['data-testid'] as string | undefined}
      value={value ?? defaultValue}
      onChange={(e) => onChange?.(e.target.value)}
    />
  ),
}));

vi.mock('@/components/ui/resizable', () => ({
  ResizablePanelGroup: ({ children, className, id }: { children: React.ReactNode; className?: string; id?: string }) => (
    <div className={className} data-group-id={id}>{children}</div>
  ),
  ResizablePanel: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  ResizableHandle: (props: React.HTMLAttributes<HTMLDivElement>) => <div {...props} />,
}));

vi.mock('@/components/ui/dropdown-menu', () => {
  const Ctx = React.createContext<{ open: boolean; setOpen: (v: boolean) => void } | null>(null);
  return {
    DropdownMenu: ({ children }: { children: React.ReactNode }) => {
      const [open, setOpen] = React.useState(false);
      return <Ctx.Provider value={{ open, setOpen }}>{children}</Ctx.Provider>;
    },
    DropdownMenuTrigger: ({ children, asChild }: { children: React.ReactElement; asChild?: boolean }) => {
      const ctx = React.useContext(Ctx);
      if (!asChild) return children;
      return React.cloneElement(children, {
        onClick: (e: React.MouseEvent) => {
          (children.props as { onClick?: (e: React.MouseEvent) => void }).onClick?.(e);
          ctx?.setOpen(!ctx?.open);
        },
      } as React.HTMLAttributes<HTMLElement>);
    },
    DropdownMenuContent: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => {
      const ctx = React.useContext(Ctx);
      if (!ctx?.open) return null;
      return <div role="menu" {...props}>{children}</div>;
    },
    DropdownMenuItem: ({
      children,
      onClick,
      onSelect,
      ...props
    }: React.HTMLAttributes<HTMLDivElement> & { onSelect?: (e: Event) => void }) => (
      <div
        role="menuitem"
        onClick={(e) => {
          onSelect?.(e as unknown as Event);
          onClick?.(e);
        }}
        {...props}
      >
        {children}
      </div>
    ),
    // Used by the AI Helper's chat-history menu.
    DropdownMenuSeparator: () => <hr />,
    DropdownMenuCheckboxItem: ({
      children,
      onCheckedChange,
      checked,
      ...props
    }: React.HTMLAttributes<HTMLDivElement> & {
      checked?: boolean;
      onCheckedChange?: (checked: boolean) => void;
    }) => (
      <div
        role="menuitemcheckbox"
        aria-checked={checked}
        onClick={() => onCheckedChange?.(!checked)}
        {...props}
      >
        {children}
      </div>
    ),
  };
});

describe('DocumentViewer Component', () => {
  const mockOnExecute = vi.fn();
  const mockOnExecuteAggregate = vi.fn();
  const mockOnExplain = vi.fn();
  const mockOnExplainAggregate = vi.fn().mockResolvedValue('{}');

  beforeEach(() => {
    vi.clearAllMocks();
    // The AI Helper now persists per-collection transcripts to localStorage, so
    // without this a conversation from an earlier test seeds the next one.
    localStorage.clear();
  });

  it('renders breadcrumbs and query inputs correctly', () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        connectionUser="app-user"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      />
    );

    // Verify breadcrumbs — the user crumb is driven by the connectionUser prop
    expect(screen.getByText('app-user')).toBeInTheDocument();
    expect(screen.getByText(/test-conn/)).toBeInTheDocument();
    expect(screen.getByText('test-db')).toBeInTheDocument();
    expect(screen.getByText('test-coll')).toBeInTheDocument();

    // Verify labels
    expect(screen.getByText('Query')).toBeInTheDocument();
    expect(screen.getByText('Projection')).toBeInTheDocument();
    expect(screen.getByText('Sort')).toBeInTheDocument();
    expect(screen.getByText('Skip')).toBeInTheDocument();
    expect(screen.getByText('Limit')).toBeInTheDocument();
  });

  it('renders Export/Import in the top toolbar and fires their handlers', () => {
    const onOpenExport = vi.fn();
    const onImport = vi.fn();
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        onOpenExport={onOpenExport}
        onImport={onImport}
        loading={false}
      />
    );

    fireEvent.click(screen.getByTestId('export-btn'));
    expect(onOpenExport).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId('import-btn'));
    expect(onImport).toHaveBeenCalledTimes(1);
  });

  it('accepts a query pasted with smart quotes, and says why when one will not parse', async () => {
    // The bug: a query copied out of a browser or a chat arrives with `“ ”`,
    // which reads as correct on screen and was rejected as "Invalid query" with
    // no reason given.
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      />
    );

    const filterInput = screen.getByTestId('query-filter-input');
    fireEvent.change(filterInput, { target: { value: 'domain: “account.test.com”' } });
    await waitFor(() => {
      expect(screen.queryByText('Invalid query')).not.toBeInTheDocument();
    });

    // And when something really is wrong, the badge carries the reason.
    fireEvent.change(filterInput, { target: { value: '{invalid' } });
    const badge = await screen.findByText('Invalid query');
    await waitFor(() => expect(badge.getAttribute('title')).toBeTruthy());

    // Our own failures have a translated message; only the parser's are stuck
    // in English. A bare `5` is not a query object.
    fireEvent.change(filterInput, { target: { value: '5' } });
    await waitFor(() =>
      expect(screen.getByText('Invalid query').getAttribute('title')).not.toBe(
        'Query must be an object'
      )
    );
  });

  it('runs a /g regex query and says the flag was ignored (#312)', async () => {
    // The bug: `{"name": /test/g}` was rejected outright, and the badge said
    // "Invalid JSON" — so the reporter concluded regex was unsupported. It runs
    // now; `g` just cannot survive the trip to BSON, and the bar says so.
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      />
    );

    const filterInput = screen.getByTestId('query-filter-input');
    fireEvent.change(filterInput, { target: { value: '{"name": /test/g}' } });

    // Advisory, not an error: the query stays valid and Run stays enabled.
    const notice = await screen.findByTestId('query-notice-badge');
    expect(notice.getAttribute('title')).toContain('g');
    expect(screen.queryByTestId('query-invalid-badge')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    await waitFor(() => expect(mockOnExecute).toHaveBeenCalled());
    const [{ filter }] = mockOnExecute.mock.calls.at(-1)!;
    expect(JSON.parse(filter)).toEqual({
      name: { $regularExpression: { pattern: 'test', options: '' } },
    });

    // A regex with only supported flags draws no notice at all.
    fireEvent.change(filterInput, { target: { value: '{"name": /test/i}' } });
    await waitFor(() =>
      expect(screen.queryByTestId('query-notice-badge')).not.toBeInTheDocument()
    );
  });

  it('performs JSON validation on typing', async () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      />
    );

    const filterInput = screen.getByTestId('query-filter-input');
    
    // Type invalid JSON
    fireEvent.change(filterInput, { target: { value: '{invalid' } });
    await waitFor(() => {
      expect(screen.getByText('Invalid query')).toBeInTheDocument();
    });

    // Fix to valid JSON
    fireEvent.change(filterInput, { target: { value: '{"key": "value"}' } });
    await waitFor(() => {
      expect(screen.queryByText('Invalid query')).not.toBeInTheDocument();
    });
  });

  it('submits valid queries on clicking Run button', () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      />
    );

    // Click execute
    const runBtn = screen.getByRole('button', { name: 'Run' });
    fireEvent.click(runBtn);

    expect(mockOnExecute).toHaveBeenCalledWith({
      filter: '{}',
      sort: '{}',
      projection: '{}',
      limit: 50,
      skip: 0
    });
  });

  it('opens the current find query in mongosh', () => {
    const mockOnOpenShell = vi.fn();
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        onOpenShell={mockOnOpenShell}
        loading={false}
      />
    );

    fireEvent.change(screen.getByTestId('query-filter-input'), { target: { value: '{"age":{"$gt":21}}' } });
    fireEvent.change(screen.getByTestId('sort-query-input'), { target: { value: '{"age":-1}' } });

    fireEvent.click(screen.getByRole('button', { name: /open query in/i }));
    fireEvent.click(screen.getByText('Open in mongosh'));

    expect(mockOnOpenShell).toHaveBeenCalledWith(
      'db.getCollection("test-coll").find({"age":{"$gt":21}}).sort({"age":-1}).skip(0).limit(50)'
    );
  });

  it('triggers clear icons to reset fields', async () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      />
    );

    const filterInput = screen.getByTestId('query-filter-input');
    fireEvent.change(filterInput, { target: { value: '{"a": 1}' } });
    
    const clearBtn = screen.getByTitle('Clear Filter');
    fireEvent.click(clearBtn);

    expect(filterInput).toHaveValue('');
    expect(screen.getByText('Cleared filter parameters')).toBeInTheDocument();
  });

  it('shows toasts in the active locale (#123)', async () => {
    const { i18next } = await import('@/lib/i18n');
    await i18next.changeLanguage('de');
    try {
      render(
        <DocumentViewer
          connectionName="test-conn"
          databaseName="test-db"
          collectionName="test-coll"
          onExecute={mockOnExecute}
          onExplain={mockOnExplain}
          loading={false}
        />
      );
      fireEvent.change(screen.getByTestId('query-filter-input'), { target: { value: '{"a": 1}' } });
      // FindQueryBar's own "Clear Filter" tooltip is now localized (documents
      // namespace, Task 1 of the i18n plan) — select on the stable
      // data-testid rather than the (now German) tooltip text.
      fireEvent.click(screen.getByTestId('query-clear-filter'));
      // "geleert", not "zurückgesetzt": the toast has to use the same verb as
      // the button that fires it (findQueryBar.tooltips.clearFilter = "Filter
      // leeren"), and German needs the Clear/Reset distinction English keeps —
      // the toolbar has separate resetSkip/resetLimit actions.
      expect(await screen.findByText('Filterparameter geleert')).toBeInTheDocument();
    } finally {
      await i18next.changeLanguage('en');
    }
  });

  it('re-translates a parse error when the language changes', async () => {
    const { i18next } = await import('@/lib/i18n');
    try {
      render(
        <DocumentViewer
          connectionName="test-conn"
          databaseName="test-db"
          collectionName="test-coll"
          onExecute={mockOnExecute}
          onExplain={mockOnExplain}
          loading={false}
        />
      );
      // A bare value is not a query object — one of our own errors, so it has
      // a translated message rather than the parser's English one.
      fireEvent.change(screen.getByTestId('query-filter-input'), { target: { value: '5' } });
      const english = await waitFor(() => {
        const title = screen.getByTestId('query-invalid-badge').getAttribute('title');
        expect(title).toBeTruthy();
        return title;
      });

      await act(async () => {
        await i18next.changeLanguage('de');
      });

      await waitFor(() =>
        expect(screen.getByTestId('query-invalid-badge').getAttribute('title')).not.toBe(english)
      );
    } finally {
      await act(async () => {
        await i18next.changeLanguage('en');
      });
    }
  });

  it('toggles visual query builder panel', () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
        availableFields={['_id', 'age', 'name']}
      />
    );

    expect(screen.queryByTestId('query-builder-panel')).not.toBeInTheDocument();

    const toggleBtn = screen.getByTestId('toggle-query-builder');
    fireEvent.click(toggleBtn);

    expect(screen.getByTestId('query-builder-panel')).toBeInTheDocument();

    // Click close/X button in the panel
    const closeBtn = screen.getByTitle('Close Panel');
    fireEvent.click(closeBtn);
    expect(screen.queryByTestId('query-builder-panel')).not.toBeInTheDocument();
  });

  it('adds, updates, and deletes rules compiling in real-time', async () => {
    const { container } = render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
        availableFields={['_id', 'age', 'name']}
      />
    );

    // Toggle builder open
    fireEvent.click(screen.getByTestId('toggle-query-builder'));

    // Check first rule field select is initialized to _id
    const fieldSelect = container.querySelector('select[data-testid^="rule-field-"]') as HTMLSelectElement;
    expect(fieldSelect).toBeInTheDocument();
    expect(fieldSelect.value).toBe('_id');

    // Change field to 'age'
    fireEvent.change(fieldSelect, { target: { value: 'age' } });

    // Change operator to '$gt'
    const opSelect = container.querySelector('select[data-testid^="rule-operator-"]') as HTMLSelectElement;
    fireEvent.change(opSelect, { target: { value: '$gt' } });

    // Type value '21'
    const valInput = container.querySelector('input[data-testid^="rule-value-"]') as HTMLInputElement;
    fireEvent.change(valInput, { target: { value: '21' } });

    // Verify filter input got updated
    const filterInput = screen.getByTestId('query-filter-input') as HTMLInputElement;
    await waitFor(() => {
      const query = JSON.parse(filterInput.value);
      expect(query).toEqual({ age: { $gt: 21 } });
    });

    // Add another rule
    const addRuleBtn = screen.getByRole('button', { name: 'Add Rule' });
    fireEvent.click(addRuleBtn);

    // Get all rules field selects
    const fieldSelects = container.querySelectorAll('select[data-testid^="rule-field-"]');
    expect(fieldSelects).toHaveLength(2);

    // Change second rule to custom field 'metadata.user'
    fireEvent.change(fieldSelects[1], { target: { value: '__custom__' } });
    const customFieldInput = container.querySelector('input[data-testid^="rule-field-custom-"]') as HTMLInputElement;
    expect(customFieldInput).toBeInTheDocument();
    fireEvent.change(customFieldInput, { target: { value: 'metadata.user' } });

    // Type second rule value 'admin'
    const valInputs = container.querySelectorAll('input[data-testid^="rule-value-"]');
    fireEvent.change(valInputs[1], { target: { value: '"admin"' } }); // quoted string

    await waitFor(() => {
      const query = JSON.parse(filterInput.value);
      expect(query).toEqual({ 
        age: { $gt: 21 },
        'metadata.user': 'admin'
      });
    });

    // Delete first rule
    const deleteBtns = screen.getAllByTitle('Remove Rule');
    fireEvent.click(deleteBtns[0]);

    await waitFor(() => {
      const query = JSON.parse(filterInput.value);
      expect(query).toEqual({ 
        'metadata.user': 'admin'
      });
    });
  });

  it('synchronizes query input changes back to builder rules (bidirectional sync)', async () => {
    const { container } = render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
        availableFields={['_id', 'age', 'name']}
      />
    );

    // Start with a query in the filter input
    const filterInput = screen.getByTestId('query-filter-input') as HTMLInputElement;
    fireEvent.change(filterInput, { target: { value: '{"age": {"$gte": 18}}' } });

    // Open query builder
    fireEvent.click(screen.getByTestId('toggle-query-builder'));

    // Verify rules match the query
    const fieldSelect = container.querySelector('select[data-testid^="rule-field-"]') as HTMLSelectElement;
    const opSelect = container.querySelector('select[data-testid^="rule-operator-"]') as HTMLSelectElement;
    const valInput = container.querySelector('input[data-testid^="rule-value-"]') as HTMLInputElement;

    expect(fieldSelect.value).toBe('age');
    expect(opSelect.value).toBe('$gte');
    expect(valInput.value).toBe('18');

    // Change query input directly
    fireEvent.change(filterInput, { target: { value: '{"name": "Alice"}' } });

    // Verify builder rules synchronized
    await waitFor(() => {
      const currentFieldSelect = container.querySelector('select[data-testid^="rule-field-"]') as HTMLSelectElement;
      const currentOpSelect = container.querySelector('select[data-testid^="rule-operator-"]') as HTMLSelectElement;
      const currentValInput = container.querySelector('input[data-testid^="rule-value-"]') as HTMLInputElement;

      expect(currentFieldSelect.value).toBe('name');
      expect(currentOpSelect.value).toBe('$eq');
      expect(currentValInput.value).toBe('Alice');
    });

    // Enter invalid JSON in input
    fireEvent.change(filterInput, { target: { value: '{invalid' } });

    // Verify rules NOT affected
    await waitFor(() => {
      const currentFieldSelect = container.querySelector('select[data-testid^="rule-field-"]') as HTMLSelectElement;
      expect(currentFieldSelect.value).toBe('name');
    });
  });

  it('supports projection rules compilation and bidirectional sync', async () => {
    const { container } = render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
        availableFields={['_id', 'age', 'name']}
      />
    );

    // Start with a projection in the input
    const projectionInput = screen.getByTestId('projection-query-input') as HTMLInputElement;
    fireEvent.change(projectionInput, { target: { value: '{"name": 1}' } });

    // Open query builder
    fireEvent.click(screen.getByTestId('toggle-query-builder'));

    // Verify projection rules match
    const projFieldSelect = container.querySelector('select[data-testid^="projection-field-"]') as HTMLSelectElement;
    const projIncludeSelect = container.querySelector('select[data-testid^="projection-include-"]') as HTMLSelectElement;

    expect(projFieldSelect.value).toBe('name');
    expect(projIncludeSelect.value).toBe('1');

    // Change visual rule field to 'age' and include to Exclude (0)
    fireEvent.change(projFieldSelect, { target: { value: 'age' } });
    fireEvent.change(projIncludeSelect, { target: { value: '0' } });

    // Verify input updated
    await waitFor(() => {
      expect(JSON.parse(projectionInput.value)).toEqual({ age: 0 });
    });

    // Change input query directly
    fireEvent.change(projectionInput, { target: { value: '{"name": 0, "_id": 1}' } });

    // Verify rules synchronized
    await waitFor(() => {
      const rulesRows = container.querySelectorAll('div[data-testid^="projection-rule-"]');
      expect(rulesRows).toHaveLength(2);
    });
  });

  it('supports sort rules compilation and bidirectional sync', async () => {
    const { container } = render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
        availableFields={['_id', 'age', 'name']}
      />
    );

    // Open query builder
    fireEvent.click(screen.getByTestId('toggle-query-builder'));

    // Add a sort rule
    const sortDropzone = screen.getByTestId('sort-dropzone');
    fireEvent.click(sortDropzone);

    const sortFieldSelect = container.querySelector('select[data-testid^="sort-field-"]') as HTMLSelectElement;
    const sortDirSelect = container.querySelector('select[data-testid^="sort-direction-"]') as HTMLSelectElement;

    // Default is _id: 1
    expect(sortFieldSelect.value).toBe('_id');
    expect(sortDirSelect.value).toBe('1');

    // Change to age: -1
    fireEvent.change(sortFieldSelect, { target: { value: 'age' } });
    fireEvent.change(sortDirSelect, { target: { value: '-1' } });

    const sortInput = screen.getByTestId('sort-query-input') as HTMLInputElement;
    await waitFor(() => {
      expect(JSON.parse(sortInput.value)).toEqual({ age: -1 });
    });

    // Sync from input back to sort builder rules
    fireEvent.change(sortInput, { target: { value: '{"name": 1}' } });
    await waitFor(() => {
      const currentSortFieldSelect = container.querySelector('select[data-testid^="sort-field-"]') as HTMLSelectElement;
      const currentSortDirSelect = container.querySelector('select[data-testid^="sort-direction-"]') as HTMLSelectElement;
      expect(currentSortFieldSelect.value).toBe('name');
      expect(currentSortDirSelect.value).toBe('1');
    });
  });

  it('allows disabling and enabling cards via checkboxes clearing and compiling queries', async () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
        availableFields={['_id', 'age', 'name']}
      />
    );

    const filterInput = screen.getByTestId('query-filter-input') as HTMLInputElement;
    const projectionInput = screen.getByTestId('projection-query-input') as HTMLInputElement;
    const sortInput = screen.getByTestId('sort-query-input') as HTMLInputElement;

    // Start with values
    fireEvent.change(filterInput, { target: { value: '{"age": 30}' } });
    fireEvent.change(projectionInput, { target: { value: '{"name": 1}' } });
    fireEvent.change(sortInput, { target: { value: '{"_id": -1}' } });

    // Open query builder
    fireEvent.click(screen.getByTestId('toggle-query-builder'));

    // Get checkboxes
    const queryCheckbox = screen.getByTestId('query-enable-checkbox') as HTMLInputElement;
    const projectionCheckbox = screen.getByTestId('projection-enable-checkbox') as HTMLInputElement;
    const sortCheckbox = screen.getByTestId('sort-enable-checkbox') as HTMLInputElement;

    expect(queryCheckbox.checked).toBe(true);
    expect(projectionCheckbox.checked).toBe(true);
    expect(sortCheckbox.checked).toBe(true);

    // Uncheck projection
    fireEvent.click(projectionCheckbox);
    expect(projectionCheckbox.checked).toBe(false);
    expect(projectionInput.value).toBe('');

    // Uncheck sort
    fireEvent.click(sortCheckbox);
    expect(sortCheckbox.checked).toBe(false);
    expect(sortInput.value).toBe('');

    // Check projection back
    fireEvent.click(projectionCheckbox);
    expect(projectionCheckbox.checked).toBe(true);
    // Compiles rules back
    await waitFor(() => {
      expect(JSON.parse(projectionInput.value)).toEqual({ name: 1 });
    });
  });

  it('compiles match types with $or and $and correctly', async () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
        availableFields={['_id', 'age', 'name']}
      />
    );

    // Start with a query
    const filterInput = screen.getByTestId('query-filter-input') as HTMLInputElement;
    fireEvent.change(filterInput, { target: { value: '{"$or": [{"age": 21}, {"name": "Bob"}]}' } });

    // Open query builder
    fireEvent.click(screen.getByTestId('toggle-query-builder'));

    // Check match type select has value 'or'
    const matchTypeSelect = screen.getByTestId('query-match-type') as HTMLSelectElement;
    expect(matchTypeSelect.value).toBe('or');

    // Add a rule to the $or list
    const addRuleBtn = screen.getByTestId('query-add-rule-btn');
    fireEvent.click(addRuleBtn);

    // Change the match type back to 'and'
    fireEvent.change(matchTypeSelect, { target: { value: 'and' } });

    await waitFor(() => {
      const compiled = JSON.parse(filterInput.value);
      expect(compiled).not.toHaveProperty('$or');
    });
  });

  it('resizes the right visual query builder panel via drag handle', () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
        availableFields={['_id', 'age', 'name']}
      />
    );

    // Open query builder
    fireEvent.click(screen.getByTestId('toggle-query-builder'));

    const panel = screen.getByTestId('query-builder-panel');
    const resizer = screen.getByTestId('query-builder-resizer');

    expect(panel).toBeInTheDocument();
    expect(resizer).toBeInTheDocument();
  });

  it('automatically triggers explain query when the Explain Plan tab is clicked', async () => {
    const { DataGrid } = await import('../DataGrid');
    mockOnExplain.mockResolvedValue('{"queryPlanner": {}}');

    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      >
        <DataGrid documents={[]} explainResult={null} />
      </DocumentViewer>
    );

    // Get the Explain Plan tab and click it
    const explainTab = screen.getByTestId('explain-plan-tab');
    expect(explainTab).toBeInTheDocument();

    await act(async () => {
      fireEvent.click(explainTab);
    });

    // Verify it automatically triggers onExplain with the filter query (default '{}')
    expect(mockOnExplain).toHaveBeenCalledWith('{}');
  });

  it('does not offer aggregation where it is blocked', () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExecuteAggregate={mockOnExecuteAggregate}
        onExplain={mockOnExplain}
        aggregateBlocked
        loading={false}
      />
    );

    expect(screen.getByTestId('mode-aggregate-tab')).toBeDisabled();
  });

  it('does not explain where explain is blocked', async () => {
    const { DataGrid } = await import('../DataGrid');
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        explainBlocked
        loading={false}
      >
        <DataGrid documents={[]} explainResult={null} />
      </DocumentViewer>
    );

    await act(async () => {
      fireEvent.click(screen.getByTestId('explain-plan-tab'));
    });

    expect(mockOnExplain).not.toHaveBeenCalled();
  });

  it('toggles aggregation pipeline editor mode and adds/moves/deletes stages', async () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExecuteAggregate={mockOnExecuteAggregate}
        onExplain={mockOnExplain}
        loading={false}
      />
    );

    // Switch to Aggregation mode
    const aggTab = screen.getByTestId('mode-aggregate-tab');
    fireEvent.click(aggTab);

    // Expect aggregation editor to be visible
    expect(screen.getByTestId('aggregation-pipeline-editor')).toBeInTheDocument();
    expect(screen.getByText('1 stage')).toBeInTheDocument();

    // Add stage
    const addBtn = screen.getByRole('button', { name: /add stage/i });
    fireEvent.click(addBtn);
    expect(screen.getByText('2 stages')).toBeInTheDocument();

    // Verify stage textareas
    const stage0 = screen.getByTestId('pipeline-stage-0');
    const stage1 = screen.getByTestId('pipeline-stage-1');
    expect(stage0).toBeInTheDocument();
    expect(stage1).toBeInTheDocument();

    // Run query in aggregate mode: the full pipeline is sent (every stage runs),
    // not collapsed into a find().
    const runBtn = screen.getByRole('button', { name: 'Run' });
    fireEvent.click(runBtn);
    expect(mockOnExecuteAggregate).toHaveBeenCalledWith([
      { $match: {} },
      { $match: {} },
    ]);
    expect(mockOnExecute).not.toHaveBeenCalled();
  });

  it('sends a $count pipeline through the aggregate executor', () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExecuteAggregate={mockOnExecuteAggregate}
        onExplain={mockOnExplain}
        loading={false}
      />
    );

    fireEvent.click(screen.getByTestId('mode-aggregate-tab'));

    // Stage 0: $match (default operator) with a filter.
    const stage0 = screen.getByTestId('pipeline-stage-0');
    fireEvent.change(stage0.querySelector('textarea')!, {
      target: { value: '{ "majorVersion": 4 }' },
    });

    // Stage 1: $count.
    fireEvent.click(screen.getByRole('button', { name: /add stage/i }));
    const stage1 = screen.getByTestId('pipeline-stage-1');
    pickStageOperator(stage1, '$count');
    fireEvent.change(stage1.querySelector('textarea')!, { target: { value: '"count"' } });

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(mockOnExecuteAggregate).toHaveBeenCalledWith([
      { $match: { majorVersion: 4 } },
      { $count: 'count' },
    ]);
  });

  it('explains the FULL aggregation pipeline, not a collapsed $match (M1)', async () => {
    const { DataGrid } = await import('../DataGrid');
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExecuteAggregate={mockOnExecuteAggregate}
        onExplain={mockOnExplain}
        onExplainAggregate={mockOnExplainAggregate}
        loading={false}
      >
        <DataGrid documents={[]} explainResult={null} />
      </DocumentViewer>
    );

    fireEvent.click(screen.getByTestId('mode-aggregate-tab'));

    // Stage 0: $match; Stage 1: $group.
    const stage0 = screen.getByTestId('pipeline-stage-0');
    fireEvent.change(stage0.querySelector('textarea')!, {
      target: { value: '{ "category": "Electronics" }' },
    });
    fireEvent.click(screen.getByRole('button', { name: /add stage/i }));
    const stage1 = screen.getByTestId('pipeline-stage-1');
    pickStageOperator(stage1, '$group');
    fireEvent.change(stage1.querySelector('textarea')!, {
      target: { value: '{ "_id": "$category", "n": { "$sum": 1 } }' },
    });

    // Trigger Explain via the explain tab.
    await act(async () => {
      fireEvent.click(screen.getByTestId('explain-plan-tab'));
    });

    // The whole pipeline is explained — find-explain is not used in aggregate mode.
    expect(mockOnExplainAggregate).toHaveBeenCalledTimes(1);
    const sent = JSON.parse(mockOnExplainAggregate.mock.calls[0][0]);
    expect(sent).toEqual([
      { $match: { category: 'Electronics' } },
      { $group: { _id: '$category', n: { $sum: 1 } } },
    ]);
    expect(mockOnExplain).not.toHaveBeenCalled();
  });

  it('chats with the backend, shows explanation + query card, and inserts a find query (C5)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'generate_mql_query') {
        return Promise.resolve(
          { query: '{"explanation":"Finds users older than 25, newest first.","queryType":"find","filter":{"age":{"$gt":25}},"sort":{"age":-1},"pipeline":[]}' }
        );
      }
      return Promise.resolve(undefined);
    });

    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
        availableFields={['age', 'name']}
      />
    );

    fireEvent.click(screen.getByTestId('toggle-ai-helper'));
    expect(screen.getByTestId('ai-helper-panel')).toBeInTheDocument();

    fireEvent.change(screen.getByTestId('chat-input'), {
      target: { value: 'Find users older than 25 sorted by age' },
    });
    fireEvent.click(screen.getByTestId('chat-send-btn'));

    // It called the backend command with the prompt + an (empty, first-turn) history.
    await waitFor(() => {
      const call = mockInvoke.mock.calls.find((c) => c[0] === 'generate_mql_query');
      expect(call).toBeTruthy();
      expect(call![1]).toMatchObject({
        prompt: 'Find users older than 25 sorted by age',
        collection: 'test-coll',
        history: [],
      });
    });

    // The explanation renders as the assistant message, and a query card appears.
    expect(await screen.findByText(/Finds users older than 25/)).toBeInTheDocument();
    expect(screen.getByTestId('chat-query-card')).toBeInTheDocument();

    // Insert applies the find query to the editor; panel stays open.
    fireEvent.click(screen.getByTestId('chat-insert-btn'));
    expect(screen.getByTestId('ai-helper-panel')).toBeInTheDocument();
    expect((screen.getByTestId('query-filter-input') as HTMLInputElement).value.replace(/\s+/g, '')).toBe('{"age":{"$gt":25}}');
    expect((screen.getByTestId('sort-query-input') as HTMLInputElement).value.replace(/\s+/g, '')).toBe('{"age":-1}');

    // Insert & run applies the query AND executes it immediately.
    fireEvent.click(screen.getByTestId('chat-insert-run-btn'));
    expect(mockOnExecute).toHaveBeenCalled();
  });

  it('auto-switches to aggregation mode when the chat returns a pipeline (C5)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'generate_mql_query') {
        return Promise.resolve(
          { query: '{"explanation":"Average order total per customer.","queryType":"aggregate","filter":{},"sort":{},"pipeline":[{"$group":{"_id":"$customer","avg":{"$avg":"$total"}}}]}' }
        );
      }
      return Promise.resolve(undefined);
    });

    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="orders"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      />
    );

    fireEvent.click(screen.getByTestId('toggle-ai-helper'));
    fireEvent.change(screen.getByTestId('chat-input'), { target: { value: 'average order total per customer' } });
    fireEvent.click(screen.getByTestId('chat-send-btn'));

    expect(await screen.findByTestId('chat-query-card')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('chat-insert-btn'));

    // Inserting a pipeline switches the editor to aggregation mode and fills a stage.
    const stage = await screen.findByTestId('pipeline-stage-0');
    expect(stage).toBeInTheDocument();
    // The stage's operator select is set to $group.
    expect(stageOperatorPicker(stage)).toHaveTextContent('$group');
  });

  it('multi-turn: sends prior conversation as history on the second message (C5)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'generate_mql_query') {
        return Promise.resolve(
          { query: '{"explanation":"ok","queryType":"find","filter":{"a":1},"sort":{},"pipeline":[]}' }
        );
      }
      return Promise.resolve(undefined);
    });

    render(
      <DocumentViewer
        connectionName="c" databaseName="d" collectionName="coll"
        onExecute={mockOnExecute} onExplain={mockOnExplain} loading={false}
      />
    );

    fireEvent.click(screen.getByTestId('toggle-ai-helper'));
    fireEvent.change(screen.getByTestId('chat-input'), { target: { value: 'find a=1' } });
    fireEvent.click(screen.getByTestId('chat-send-btn'));
    await screen.findByTestId('chat-query-card');

    fireEvent.change(screen.getByTestId('chat-input'), { target: { value: 'now also sort by b' } });
    fireEvent.click(screen.getByTestId('chat-send-btn'));

    await waitFor(() => {
      const calls = mockInvoke.mock.calls.filter((c) => c[0] === 'generate_mql_query');
      expect(calls.length).toBe(2);
      // Second call carries the first turn (user + assistant) as history.
      const history = calls[1][1].history;
      expect(history.length).toBe(2);
      expect(history[0]).toMatchObject({ role: 'user', content: 'find a=1' });
      expect(history[1].role).toBe('assistant');
    });
  });

  it('shows an error message in the chat when generation fails (C5)', async () => {
    mockInvoke.mockImplementation(() =>
      Promise.reject('No Anthropic API key set. Add one in Settings to use the query assistant.')
    );

    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      />
    );

    fireEvent.click(screen.getByTestId('toggle-ai-helper'));
    fireEvent.change(screen.getByTestId('chat-input'), { target: { value: 'active users' } });
    fireEvent.click(screen.getByTestId('chat-send-btn'));

    expect(await screen.findByText(/API key/i)).toBeInTheDocument();
    expect(screen.queryByTestId('chat-query-card')).not.toBeInTheDocument();
  });
});

describe('builderStateToQuery', () => {
  it('serializes find-mode builder state', () => {
    const q = builderStateToQuery({
      queryMode: 'find',
      filterQuery: '{"age":{"$gt":30}}',
      sortQuery: '{"age":-1}',
      projectionQuery: '{"name":1}',
      limit: '25',
      skip: '5',
      stages: [],
    });
    expect(q).toEqual({
      queryType: 'find',
      filter: { age: { $gt: 30 } },
      sort: { age: -1 },
      projection: { name: 1 },
      limit: 25,
      skip: 5,
    });
  });

  it('serializes aggregate-mode builder state, dropping empty stages', () => {
    const q = builderStateToQuery({
      queryMode: 'aggregate',
      filterQuery: '{}',
      sortQuery: '{}',
      projectionQuery: '{}',
      limit: '50',
      skip: '0',
      stages: [
        { id: 's1', operator: '$match', content: '{"active":true}' },
        { id: 's2', operator: '$count', content: '"n"' },
        { id: 's3', operator: '$sort', content: '   ' },
      ],
    });
    expect(q).toEqual({
      queryType: 'aggregate',
      pipeline: [{ $match: { active: true } }, { $count: 'n' }],
    });
  });

  it('treats invalid JSON as empty objects in find mode', () => {
    const q = builderStateToQuery({
      queryMode: 'find',
      filterQuery: 'not json',
      sortQuery: '',
      projectionQuery: '{}',
      limit: 'x',
      skip: '',
      stages: [],
    });
    expect(q).toEqual({
      queryType: 'find',
      filter: {},
      sort: {},
      projection: {},
      limit: 50,
      skip: 0,
    });
  });
});

describe('DocumentViewer query persistence (H1)', () => {
  const onExecute = vi.fn();
  const onExecuteAggregate = vi.fn();
  const onExplain = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('reports the builder state when it changes, not on every parent re-render', () => {
    // App passes a new arrow each render. Each report is mirrored to the
    // backend (update_tab_state), so an unrelated re-render must not send one.
    const props = { connectionName: 'Local', databaseName: 'sales_db', collectionName: 'customers', onExecute, onExplain, loading: false };
    const first = vi.fn();
    const { rerender } = render(<DocumentViewer {...props} onBuilderStateChange={(s) => first(s)} />);
    const second = vi.fn();
    rerender(
      <DialogProvider>
        <DocumentViewer {...props} onBuilderStateChange={(s) => second(s)} />
      </DialogProvider>
    );
    expect(second).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('mode-aggregate-tab'));
    expect(second).toHaveBeenCalledWith(expect.objectContaining({ queryMode: 'aggregate' }));
  });

  it('saves the current query via save_query (H1)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: null });
      }
      return Promise.resolve(undefined);
    });

    render(
      <DocumentViewer
        connectionName="Local"
        databaseName="sales_db"
        collectionName="customers"
        onExecute={onExecute}
        onExecuteAggregate={onExecuteAggregate}
        onExplain={onExplain}
        loading={false}
      />
    );

    fireEvent.click(screen.getByTestId('toggle-query-builder'));
    fireEvent.change(screen.getByTestId('query-filter-input'), {
      target: { value: '{"age":{"$gt":30}}' },
    });
    fireEvent.click(screen.getByText('Save query'));
    fireEvent.click(screen.getByTestId('save-query-item'));

    const input = await screen.findByTestId('dialog-input');
    fireEvent.change(input, { target: { value: 'My adults query' } });
    fireEvent.click(screen.getByTestId('dialog-confirm'));

    await waitFor(() => {
      const save = calls.find((c) => c.cmd === 'save_query');
      expect(save).toBeTruthy();
      expect(save.args).toMatchObject({
        connectionName: 'Local',
        db: 'sales_db',
        collection: 'customers',
      });
      expect(save.args.saved.name).toBe('My adults query');
      expect(save.args.saved.query).toEqual({
        queryType: 'find',
        filter: { age: { $gt: 30 } },
        sort: {},
        projection: {},
        limit: 50,
        skip: 0,
      });
    });
  });

  it('lists saved queries and applies one on click (H1)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({
          saved: [
            {
              id: 'sq1',
              name: 'Adults',
              query: { queryType: 'find', filter: { age: { $gt: 30 } }, sort: {}, projection: {} },
              createdAt: '2026-05-30T00:00:00Z',
            },
          ],
          history: [],
          default: null,
        });
      }
      return Promise.resolve(undefined);
    });

    render(
      <DocumentViewer
        connectionName="Local"
        databaseName="sales_db"
        collectionName="customers"
        onExecute={onExecute}
        onExecuteAggregate={onExecuteAggregate}
        onExplain={onExplain}
        loading={false}
      />
    );

    fireEvent.click(screen.getByText('Load query'));
    expect(await screen.findByTestId('saved-query-sq1')).toBeInTheDocument();

    fireEvent.click(screen.getByText('Adults'));

    fireEvent.click(screen.getByTestId('toggle-query-builder'));
    await waitFor(() => {
      const input = screen.getByTestId('query-filter-input') as HTMLTextAreaElement;
      expect(input.value).toContain('"age"');
    });
  });

  it('shows a run recorded after mount in the history dropdown', async () => {
    let history: unknown[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history, default: null });
      }
      if (cmd === 'record_history') history = [args.entry];
      return Promise.resolve(undefined);
    });

    render(
      <DocumentViewer
        connectionName="Local"
        databaseName="sales_db"
        collectionName="customers"
        onExecute={onExecute}
        onExecuteAggregate={onExecuteAggregate}
        onExplain={onExplain}
        loading={false}
      />
    );
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('load_collection_queries', expect.anything())
    );

    // App records the run while this viewer is already mounted.
    await act(() =>
      recordHistory('Local', 'sales_db', 'customers', { queryType: 'find', filter: { age: 1 } })
    );

    fireEvent.click(screen.getByTestId('history-btn'));
    expect(await screen.findByTestId('history-item-0')).toHaveTextContent('"age":1');
  });
});

describe('Aggregation builder stage controls', () => {
  const renderAgg = () => {
    const onExecute = vi.fn();
    const onExecuteAggregate = vi.fn();
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={onExecute}
        onExecuteAggregate={onExecuteAggregate}
        onExplain={vi.fn()}
        loading={false}
      />
    );
    fireEvent.click(screen.getByTestId('mode-aggregate-tab'));
    return { onExecute, onExecuteAggregate };
  };

  it('excludes disabled stages from Run and dims them', () => {
    const { onExecuteAggregate } = renderAgg();
    fireEvent.click(screen.getByRole('button', { name: /add stage/i }));
    const stage1 = screen.getByTestId('pipeline-stage-1');
    pickStageOperator(stage1, '$limit');
    fireEvent.change(stage1.querySelector('textarea')!, { target: { value: '5' } });

    fireEvent.click(screen.getByLabelText('Disable stage 1'));
    expect(screen.getByTestId('pipeline-stage-0').className).toContain('is-disabled');

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(onExecuteAggregate).toHaveBeenCalledWith([{ $limit: 5 }]);
  });

  it('re-enabling a stage includes it again', () => {
    const { onExecuteAggregate } = renderAgg();
    fireEvent.click(screen.getByLabelText('Disable stage 1'));
    fireEvent.click(screen.getByLabelText('Enable stage 1'));
    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(onExecuteAggregate).toHaveBeenCalledWith([{ $match: {} }]);
  });

  it('run-to-here executes only stages up to and including the clicked one', () => {
    const { onExecuteAggregate } = renderAgg();
    fireEvent.click(screen.getByRole('button', { name: /add stage/i }));
    const stage1 = screen.getByTestId('pipeline-stage-1');
    pickStageOperator(stage1, '$limit');
    fireEvent.change(stage1.querySelector('textarea')!, { target: { value: '5' } });

    fireEvent.click(screen.getByLabelText('Run pipeline to stage 1'));
    expect(onExecuteAggregate).toHaveBeenCalledWith([{ $match: {} }]);
    expect(onExecuteAggregate).not.toHaveBeenCalledWith([{ $match: {} }, { $limit: 5 }]);
  });
});

describe('Aggregation stage body templates', () => {
  const renderAgg2 = () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={vi.fn()}
        onExecuteAggregate={vi.fn()}
        onExplain={vi.fn()}
        loading={false}
      />
    );
    fireEvent.click(screen.getByTestId('mode-aggregate-tab'));
  };

  it('inserts a template body when the operator changes on an untouched stage', () => {
    renderAgg2();
    const stage0 = screen.getByTestId('pipeline-stage-0');
    pickStageOperator(stage0, '$lookup');
    const body = (stage0.querySelector('textarea') as HTMLTextAreaElement).value;
    expect(body).toContain('"from"');
    expect(body).toContain('"localField"');
  });

  it('keeps user-edited content when the operator changes', () => {
    renderAgg2();
    const stage0 = screen.getByTestId('pipeline-stage-0');
    fireEvent.change(stage0.querySelector('textarea')!, { target: { value: '{ "region": "EU" }' } });
    pickStageOperator(stage0, '$lookup');
    expect((stage0.querySelector('textarea') as HTMLTextAreaElement).value).toBe('{ "region": "EU" }');
  });

  it('replaces a previous untouched template when switching operators again', () => {
    renderAgg2();
    const stage0 = screen.getByTestId('pipeline-stage-0');
    pickStageOperator(stage0, '$lookup');
    pickStageOperator(stage0, '$limit');
    expect((stage0.querySelector('textarea') as HTMLTextAreaElement).value).toBe('10');
  });
});

describe('Aggregation stage operator picker', () => {
  const renderStage = () => {
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={vi.fn()}
        onExecuteAggregate={vi.fn()}
        onExplain={vi.fn()}
        loading={false}
      />
    );
    fireEvent.click(screen.getByTestId('mode-aggregate-tab'));
    return screen.getByTestId('pipeline-stage-0');
  };
  const search = () => screen.getByPlaceholderText('Search stages…');
  const body = (stage: HTMLElement) => (stage.querySelector('textarea') as HTMLTextAreaElement).value;

  it('is a combobox named for its stage, showing the current operator', () => {
    const stage = renderStage();
    expect(stageOperatorPicker(stage)).toHaveAccessibleName('Stage 1 operator');
    expect(stageOperatorPicker(stage)).toHaveTextContent('$match');
  });

  it('filters the stages as you type', () => {
    const stage = renderStage();
    fireEvent.click(stageOperatorPicker(stage));
    fireEvent.change(search(), { target: { value: 'lookup' } });

    expect(screen.getByRole('option', { name: /^\$lookup\b/ })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: /^\$match\b/ })).toBeNull();
  });

  it('describes each stage in one line', () => {
    const stage = renderStage();
    fireEvent.click(stageOperatorPicker(stage));

    expect(screen.getByRole('option', { name: /^\$lookup\b/ })).toHaveTextContent('Joins documents from another collection');
  });

  it('moves with the arrow keys and picks with Enter, inserting the template', () => {
    const stage = renderStage();
    fireEvent.click(stageOperatorPicker(stage));
    fireEvent.change(search(), { target: { value: '$bucket' } });
    fireEvent.keyDown(search(), { key: 'ArrowDown' });
    fireEvent.keyDown(search(), { key: 'Enter' });

    expect(stageOperatorPicker(stage)).toHaveTextContent('$bucketAuto');
    expect(body(stage)).toContain('"buckets"');
  });

  // Each name is a prefix of, or shares a prefix with, another stage's.
  it.each(['$set', '$unset', '$setWindowFields', '$sort', '$sortByCount', '$bucket', '$bucketAuto', '$out', '$match', '$group', '$count'])(
    'picks %s when its exact name is typed and Enter pressed',
    (operator) => {
      const stage = renderStage();
      fireEvent.click(stageOperatorPicker(stage));
      fireEvent.change(search(), { target: { value: operator } });
      fireEvent.keyDown(search(), { key: 'Enter' });

      expect(stageOperatorPicker(stage)).toHaveTextContent(new RegExp(`^\\${operator}$`));
    }
  );

  it('marks a stage invalid only when its body does not parse as the shell would run it', () => {
    const stage = renderStage();
    const body = stage.querySelector('textarea')!;

    // mongosh syntax: unquoted keys, single quotes, ObjectId(), a bare number.
    for (const valid of ['{ tier: "Premium" }', "{ name: 'Alice', _id: ObjectId('507f1f77bcf86cd799439011') }", '10']) {
      fireEvent.change(body, { target: { value: valid } });
      expect(stage, valid).not.toHaveClass('border-destructive');
    }
    fireEvent.change(body, { target: { value: '{ tier }' } });
    expect(stage).toHaveClass('border-destructive');
  });

  it('points the docs link at the picked operator', () => {
    const stage = renderStage();
    pickStageOperator(stage, '$lookup');
    fireEvent.click(screen.getByRole('button', { name: '$lookup documentation' }));

    expect(mockOpenUrl).toHaveBeenLastCalledWith('https://www.mongodb.com/docs/manual/reference/operator/aggregation/lookup/');
  });
});

describe('Aggregation builder: collapse, undo/redo, $lookup form (#89)', () => {
  const renderAgg3 = () => {
    const onExecuteAggregate = vi.fn();
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={vi.fn()}
        onExecuteAggregate={onExecuteAggregate}
        onExplain={vi.fn()}
        loading={false}
      />
    );
    fireEvent.click(screen.getByTestId('mode-aggregate-tab'));
    return { onExecuteAggregate };
  };

  it('collapses a stage body without removing it from the pipeline', () => {
    const { onExecuteAggregate } = renderAgg3();
    const stage0 = screen.getByTestId('pipeline-stage-0');
    expect(stage0.querySelector('textarea')).toBeTruthy();

    fireEvent.click(screen.getByLabelText('Collapse stage 1'));
    expect(screen.getByTestId('pipeline-stage-0').querySelector('textarea')).toBeNull();

    // Collapsed is visual only — the stage still runs.
    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(onExecuteAggregate).toHaveBeenCalledWith([{ $match: {} }]);

    fireEvent.click(screen.getByLabelText('Expand stage 1'));
    expect(screen.getByTestId('pipeline-stage-0').querySelector('textarea')).toBeTruthy();
  });

  it('undoes and redoes pipeline changes', () => {
    renderAgg3();
    expect(screen.getByText('1 stage')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /add stage/i }));
    expect(screen.getByText('2 stages')).toBeInTheDocument();

    fireEvent.click(screen.getByLabelText('Undo pipeline change'));
    expect(screen.getByText('1 stage')).toBeInTheDocument();

    fireEvent.click(screen.getByLabelText('Redo pipeline change'));
    expect(screen.getByText('2 stages')).toBeInTheDocument();
  });

  it('undo restores a removed stage', () => {
    renderAgg3();
    fireEvent.click(screen.getByRole('button', { name: /add stage/i }));
    fireEvent.click(screen.getByLabelText('Remove stage 2'));
    expect(screen.getByText('1 stage')).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText('Undo pipeline change'));
    expect(screen.getByText('2 stages')).toBeInTheDocument();
  });

  it('shows a $lookup form whose inputs sync into the stage body', () => {
    renderAgg3();
    const stage0 = screen.getByTestId('pipeline-stage-0');
    pickStageOperator(stage0, '$lookup');

    // Form reflects the template body.
    const fromInput = screen.getByLabelText('$lookup from') as HTMLInputElement;
    expect(fromInput.value).toBe('collection');

    fireEvent.change(fromInput, { target: { value: 'orders' } });
    fireEvent.change(screen.getByLabelText('$lookup as'), { target: { value: 'userOrders' } });

    const body = (screen.getByTestId('pipeline-stage-0').querySelector('textarea') as HTMLTextAreaElement).value;
    expect(body).toContain('"from": "orders"');
    expect(body).toContain('"as": "userOrders"');
  });
});

describe('page size resync from the pager (#218)', () => {
  const baseProps = {
    connectionName: 'test-conn',
    databaseName: 'test-db',
    collectionName: 'test-coll',
    onExplain: vi.fn(),
    loading: false,
  };

  it('runs with the page size the pager last executed, not the one it mounted with', () => {
    // The pager writes straight to `tab.lastQuery.limit`, but the builder's own
    // `limit` was seeded once at mount and never resynced — so the next Run
    // sent the stale mount-time value and silently undid the page size the
    // user had just chosen from the pager.
    const onExecute = vi.fn();
    const { rerender } = render(
      <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 50, skip: 0, revision: 0 }} />
    );

    // User picks 100 in the pager: App re-runs, `tab.lastQuery.limit` is now
    // 100, and DocumentViewer re-renders with the newly executed values.
    rerender(
      <DialogProvider>
        <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 100, skip: 0, revision: 1 }} />
      </DialogProvider>
    );

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));

    expect(onExecute).toHaveBeenCalledWith(expect.objectContaining({ limit: 100 }));
  });

  it('runs from the first page again after the pager moved to a later page', () => {
    const onExecute = vi.fn();
    const { rerender } = render(
      <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 50, skip: 0, revision: 0 }} />
    );

    // User pages forward to page 3.
    rerender(
      <DialogProvider>
        <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 50, skip: 100, revision: 1 }} />
      </DialogProvider>
    );

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));

    expect(onExecute).toHaveBeenCalledWith(expect.objectContaining({ limit: 50, skip: 0 }));
  });

  it('leaves the limit alone on a re-render that did not change what was executed', () => {
    const onExecute = vi.fn();
    const { rerender } = render(
      <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 50, skip: 0, revision: 0 }} />
    );

    rerender(
      <DialogProvider>
        <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 50, skip: 0, revision: 0 }} />
      </DialogProvider>
    );

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(onExecute).toHaveBeenCalledWith(expect.objectContaining({ limit: 50 }));
  });

  it('does not pop the Options panel open when the pager changes the page size', () => {
    // The pager lives under the results grid and shows the page size itself, so
    // resyncing the builder from it must not trigger the disclosure's
    // "an option holds a non-default value" reveal. That reveal exists for
    // projection/sort, which have no other surface — and it is one-way, so a
    // spurious open never closes again.
    const onExecute = vi.fn();
    const { rerender } = render(
      <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 50, skip: 0, revision: 0 }} />
    );
    expect(screen.getByTestId('query-options-section').className).toContain('hidden');

    rerender(
      <DialogProvider>
        <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 100, skip: 0, revision: 1 }} />
      </DialogProvider>
    );

    expect(screen.getByTestId('query-options-section').className).toContain('hidden');
  });

  it('lets the row focus ring show across the whole field, not just the label', () => {
    // queryColClass draws the focus affordance as `ring-inset`, which is a
    // box-shadow painted UNDER child content. The editor wrapper used to set
    // its own opaque `bg-input`, so the ring survived only behind the
    // semi-transparent QUERY badge — focusing the field outlined the label
    // instead of the box. jsdom cannot compare painted pixels, so this guards
    // the invariant that makes it work: the row owns the background, the
    // editor wrapper must not repaint over it.
    render(<DocumentViewer {...baseProps} onExecute={vi.fn()} />);

    const editorWrapper = screen.getByTestId('query-filter-input').closest('div');
    const row = editorWrapper?.parentElement;

    // Drawn as an overlay pseudo-element so nothing inside the field can paint
    // over it — `ring-inset` is a box-shadow rendered under child content.
    expect(row?.className).toContain('focus-within:after:border');
    expect(row?.className).toContain('focus-within:after:absolute');
    expect(row?.className).not.toContain('ring-inset');
    expect(row?.className).toContain('bg-input/80');
    expect(editorWrapper?.className ?? '').not.toContain('bg-input');
  });

  it('keeps an unexecuted limit edit when the tab is switched away and back (Codex P2)', () => {
    // The builder cache restores an edit the user never ran. The resync effects
    // also run on mount, so they immediately replaced that restored edit with
    // the older executed value — switching tabs silently discarded it.
    const onExecute = vi.fn();
    render(
      <DocumentViewer
        {...baseProps}
        onExecute={onExecute}
        initialBuilderState={{
          queryMode: 'find',
          filterQuery: '',
          sortQuery: '',
          projectionQuery: '',
          limit: '200',
          skip: '0',
          stages: [],
        }}
        pagerRequest={{ limit: 50, skip: 0, revision: 3 }}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));

    expect(onExecute).toHaveBeenCalledWith(expect.objectContaining({ limit: 200 }));
  });

  it('keeps a limit edit made while an earlier query was still running (Codex P2)', () => {
    // The query bar stays editable during a run. When the in-flight request
    // lands, App updates lastQuery and the executed value changes — which must
    // not overwrite input the user typed after pressing Run.
    const onExecute = vi.fn();
    const { rerender } = render(
      <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 50, skip: 0, revision: 0 }} />
    );

    // User runs with 100 from the builder, then types 200 while it is loading.
    const limitInput = screen.getAllByRole('spinbutton').at(-1)!;
    fireEvent.change(limitInput, { target: { value: '200' } });

    // The earlier request completes. It was a builder Run, not a pager move, so
    // the pager request is unchanged and must not disturb the typed value.
    rerender(
      <DialogProvider>
        <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 50, skip: 0, revision: 0 }} />
      </DialogProvider>
    );

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));

    expect(onExecute).toHaveBeenCalledWith(expect.objectContaining({ limit: 200 }));
  });

  it('applies the pager page size even though App bumps the revision before the query lands', () => {
    // App's real sequence is TWO renders: bumpPagerRevision setTabs first (new
    // revision, lastQuery still old), then handleExecuteQuery resolves and
    // updates lastQuery (new values, same revision). A revision-keyed effect
    // reading the executed values therefore syncs to the STALE numbers and
    // never runs again.
    const onExecute = vi.fn();
    const { rerender } = render(
      <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 50, skip: 0, revision: 0 }} />
    );

    // The request and its revision arrive together, so there is no render in
    // which the builder can see a new revision beside a stale page size.
    rerender(
      <DialogProvider>
        <DocumentViewer {...baseProps} onExecute={onExecute} pagerRequest={{ limit: 100, skip: 0, revision: 1 }} />
      </DialogProvider>
    );

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(onExecute).toHaveBeenCalledWith(expect.objectContaining({ limit: 100 }));
  });
});

// #310: typing in the query bar became slow in proportion to how much data was
// loaded. The results grid consumes DocumentViewerContext and arrives as
// `children` — a subtree React skips when only DocumentViewer's own state
// changes — but the provider was handed a fresh object literal every render, so
// every keystroke re-rendered the whole grid.
describe('workspace split group id (#392)', () => {
  it('gives each mounted DocumentViewer its own resizable group id', () => {
    // Recently used tabs stay mounted (#345), so several collection tabs can be
    // mounted at once. react-resizable-panels looks a group up by its id; with
    // one shared id, opening the AI helper in one tab while another showed only
    // the document area threw "Invalid 2 panel layout: 100%" (#392).
    const props = {
      connectionName: 'test-conn',
      databaseName: 'test-db',
      onExecute: vi.fn(),
      onExplain: vi.fn(),
      loading: false,
    };
    render(
      <>
        <DocumentViewer {...props} collectionName="orders" />
        <DocumentViewer {...props} collectionName="invoices" />
      </>,
    );

    const ids = [...document.querySelectorAll('[data-group-id]')].map((el) => el.getAttribute('data-group-id'));
    expect(ids).toHaveLength(2);
    expect(ids.every((id) => id?.startsWith('document-viewer-workspace-'))).toBe(true);
    expect(new Set(ids).size).toBe(2);
  });
});

describe('DocumentViewer — typing does not re-render the results (#310)', () => {
  const Consumer: React.FC<{ onRender: () => void }> = ({ onRender }) => {
    // Stands in for DataGrid: consumes this context and triggers Explain
    // through it, which is where the real Explain control lives too.
    const ctx = React.useContext(DocumentViewerContext);
    onRender();
    return (
      <button data-testid="results-stand-in" onClick={() => ctx?.handleExplain()}>
        results
      </button>
    );
  };

  const mockOnExecute = vi.fn();
  const mockOnExplain = vi.fn().mockResolvedValue('{}');

  const renderWithResults = (onRender: () => void) =>
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      >
        <Consumer onRender={onRender} />
      </DocumentViewer>
    );

  it('leaves the context identity alone across keystrokes', () => {
    const onRender = vi.fn();
    renderWithResults(onRender);
    expect(screen.getByTestId('results-stand-in')).toBeInTheDocument();

    const before = onRender.mock.calls.length;
    const filterInput = screen.getByTestId('query-filter-input');
    fireEvent.change(filterInput, { target: { value: '{"a": 1}' } });
    fireEvent.change(filterInput, { target: { value: '{"a": 12}' } });
    fireEvent.change(filterInput, { target: { value: '{"a": 123}' } });

    // Three keystrokes, no extra work in the results subtree.
    expect(onRender.mock.calls.length).toBe(before);
  });

  it('still notifies consumers when the explain state actually changes', async () => {
    // The memo must not freeze the value so hard that a real update is missed:
    // explainLoading is the one field consumers legitimately need to see move.
    const onRender = vi.fn();
    renderWithResults(onRender);
    const before = onRender.mock.calls.length;
    fireEvent.click(screen.getByTestId('results-stand-in'));
    await waitFor(() => expect(onRender.mock.calls.length).toBeGreaterThan(before));
  });

  it('runs the explain that was current when it was invoked', () => {
    // The stable wrapper reads through a ref, so it must not pin the first
    // render's closure and explain a stale query.
    const onRender = vi.fn();
    renderWithResults(onRender);
    fireEvent.change(screen.getByTestId('query-filter-input'), {
      target: { value: '{"tier": "gold"}' },
    });
    fireEvent.click(screen.getByTestId('results-stand-in'));
    expect(mockOnExplain).toHaveBeenCalledWith(JSON.stringify({ tier: 'gold' }));
  });
});

describe('query storage namespace (#369 review)', () => {
  const keysUsedFor = (cmd: string) =>
    mockInvoke.mock.calls.filter((c) => c[0] === cmd).map((c) => c[1]?.connectionName);

  it('keys the stores on the store key, never on the display name', async () => {
    mockInvoke.mockClear();
    mockInvoke.mockResolvedValue({ saved: [], history: [], default: null });

    // A trial connection can be given a saved profile's display name, so the
    // name cannot be what decides whose saved queries and history these are.
    render(
      <DocumentViewer
        connectionName="Prod"
        queryStoreKey="ephemeral:1111-2222"
        databaseName="sales_db"
        collectionName="orders"
        onExecute={vi.fn()}
        onExplain={vi.fn()}
        loading={false}
      />,
    );

    await waitFor(() => expect(keysUsedFor('load_collection_queries').length).toBeGreaterThan(0));
    expect(keysUsedFor('load_collection_queries')).toContain('ephemeral:1111-2222');
    expect(keysUsedFor('load_collection_queries')).not.toContain('Prod');
  });

  it('falls back to the display name when no store key is given', async () => {
    mockInvoke.mockClear();
    mockInvoke.mockResolvedValue({ saved: [], history: [], default: null });

    // These stores were keyed on the display name before the prop existed, so a
    // caller with no opinion has to keep getting exactly that.
    render(
      <DocumentViewer
        connectionName="Prod"
        databaseName="sales_db"
        collectionName="orders"
        onExecute={vi.fn()}
        onExplain={vi.fn()}
        loading={false}
      />,
    );

    await waitFor(() => expect(keysUsedFor('load_collection_queries').length).toBeGreaterThan(0));
    expect(keysUsedFor('load_collection_queries')).toContain('Prod');
  });
});

describe('query favorites on a connection that was never saved (#369 review)', () => {
  const withSavedQuery = (storeKey?: string, ephemeral = false) => {
    mockInvoke.mockClear();
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({
          saved: [{ id: 'q1', name: 'Recent orders', query: { filter: '{}' } }],
          history: [],
          default: null,
        });
      }
      return Promise.resolve([]);
    });

    return render(
      <DocumentViewer
        connectionName="Prod"
        queryStoreKey={storeKey}
        ephemeral={ephemeral}
        databaseName="sales_db"
        collectionName="orders"
        onExecute={vi.fn()}
        onExplain={vi.fn()}
        loading={false}
      />,
    );
  };

  it('refuses the favorite instead of writing one that points at nothing', async () => {
    localStorage.clear();
    withSavedQuery('ephemeral:1111-2222', true);

    // The query lives under the ephemeral key while a favorite is keyed on the
    // display name, so Sidebar.navigateToFavorite could never match the two —
    // the favorite would report the query missing the moment it was followed.
    // The saved-query list lives behind the Load Query dropdown.
    fireEvent.click(await screen.findByRole('button', { name: /load query/i }));
    const heart = await screen.findByTestId('favorite-saved-q1');
    fireEvent.click(heart);

    expect(await screen.findByText(/before favoriting a query/i)).toBeInTheDocument();
    expect(localStorage.getItem('mqlens_favorites')).toBeNull();
  });

  it('does not mistake a saved connection named like a sentinel for a trial one', async () => {
    localStorage.clear();
    // Display names are unrestricted. Sniffing the store key for the sentinel
    // would lock this perfectly saved connection out of its own favorites.
    withSavedQuery('ephemeral:not-really-a-trial', false);

    fireEvent.click(await screen.findByRole('button', { name: /load query/i }));
    fireEvent.click(await screen.findByTestId('favorite-saved-q1'));

    await waitFor(() => expect(localStorage.getItem('mqlens_favorites')).not.toBeNull());
  });
  it('still favorites a query on an ordinary saved connection', async () => {
    localStorage.clear();
    withSavedQuery('Prod');

    // The saved-query list lives behind the Load Query dropdown.
    fireEvent.click(await screen.findByRole('button', { name: /load query/i }));
    const heart = await screen.findByTestId('favorite-saved-q1');
    fireEvent.click(heart);

    await waitFor(() =>
      expect(localStorage.getItem('mqlens_favorites')).not.toBeNull(),
    );
  });
});

describe('Aggregation stage input/output preview', () => {
  const renderAgg = (onPreviewAggregate = vi.fn().mockResolvedValue([])) => {
    const onExecuteAggregate = vi.fn();
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={vi.fn()}
        onExecuteAggregate={onExecuteAggregate}
        onPreviewAggregate={onPreviewAggregate}
        onExplain={vi.fn()}
        loading={false}
      />
    );
    fireEvent.click(screen.getByTestId('mode-aggregate-tab'));
    return { onExecuteAggregate, onPreviewAggregate };
  };
  const addStage = (index: number, operator: string, body: string) => {
    fireEvent.click(screen.getByRole('button', { name: /add stage/i }));
    const stage = screen.getByTestId(`pipeline-stage-${index}`);
    pickStageOperator(stage, operator);
    fireEvent.change(stage.querySelector('textarea')!, { target: { value: body } });
  };

  it("shows a stage's first 20 inputs next to its first 20 outputs, without touching the results", async () => {
    const onPreviewAggregate = vi.fn((pipeline: Record<string, unknown>[]) =>
      Promise.resolve(pipeline.length === 3 ? [{ _id: 'pro', n: 2 }] : [{ name: 'Ada', tier: 'pro' }]),
    );
    const { onExecuteAggregate } = renderAgg(onPreviewAggregate);
    fireEvent.change(screen.getByTestId('pipeline-stage-0').querySelector('textarea')!, { target: { value: '{ tier: "pro" }' } });
    addStage(1, '$group', '{ _id: "$tier", n: { $sum: 1 } }');

    fireEvent.click(screen.getByLabelText('Preview stage 2'));

    await waitFor(() => expect(screen.getByTestId('stage-preview-output-1')).toHaveTextContent('"n" : 2'));
    expect(screen.getByTestId('stage-preview-input-1')).toHaveTextContent('"name" : "Ada"');
    expect(onPreviewAggregate).toHaveBeenCalledWith([{ $match: { tier: 'pro' } }, { $limit: 20 }]);
    expect(onPreviewAggregate).toHaveBeenCalledWith([
      { $match: { tier: 'pro' } },
      { $group: { _id: '$tier', n: { $sum: 1 } } },
      { $limit: 20 },
    ]);
    expect(onExecuteAggregate).not.toHaveBeenCalled();

    // A second click hides it again.
    fireEvent.click(screen.getByLabelText('Preview stage 2'));
    expect(screen.queryByTestId('stage-preview-1')).toBeNull();
  });

  it('takes the collection itself as the first stage input', async () => {
    const { onPreviewAggregate } = renderAgg();
    fireEvent.click(screen.getByLabelText('Preview stage 1'));
    await waitFor(() => expect(onPreviewAggregate).toHaveBeenCalledWith([{ $limit: 20 }]));
    expect(onPreviewAggregate).toHaveBeenCalledWith([{ $match: {} }, { $limit: 20 }]);
  });

  it('says why a preview could not run', async () => {
    renderAgg(vi.fn().mockRejectedValue('unknown group operator $summ'));
    fireEvent.click(screen.getByLabelText('Preview stage 1'));
    await waitFor(() => expect(screen.getByTestId('stage-preview-0')).toHaveTextContent('unknown group operator $summ'));
  });

  it('does not preview a stage that writes', () => {
    const { onPreviewAggregate } = renderAgg();
    addStage(1, '$out', '"archive"');
    expect(screen.getByLabelText('Preview stage 2')).toBeDisabled();
    expect(onPreviewAggregate).not.toHaveBeenCalled();
  });

  it('still closes an open preview after its stage is disabled or turned into a write (#578 review)', async () => {
    renderAgg();
    const first = screen.getByTestId('pipeline-stage-0');

    fireEvent.click(screen.getByLabelText('Preview stage 1'));
    await waitFor(() => expect(screen.getByTestId('stage-preview-0')).toBeInTheDocument());
    fireEvent.click(screen.getByLabelText('Disable stage 1'));
    fireEvent.click(screen.getByLabelText('Preview stage 1'));
    expect(screen.queryByTestId('stage-preview-0')).toBeNull();
    expect(screen.getByLabelText('Preview stage 1')).toBeDisabled();

    fireEvent.click(screen.getByLabelText(/Enable stage 1/));
    fireEvent.click(screen.getByLabelText('Preview stage 1'));
    await waitFor(() => expect(screen.getByTestId('stage-preview-0')).toBeInTheDocument());
    pickStageOperator(first, '$out');
    fireEvent.click(screen.getByLabelText('Preview stage 1'));
    expect(screen.queryByTestId('stage-preview-0')).toBeNull();
  });

  it('warns that the sides are different samples when an earlier stage is $sample (#578 review)', async () => {
    renderAgg();
    const first = screen.getByTestId('pipeline-stage-0');
    pickStageOperator(first, '$sample');
    fireEvent.change(first.querySelector('textarea')!, { target: { value: '{ size: 10 }' } });
    addStage(1, '$project', '{ name: 1 }');

    fireEvent.click(screen.getByLabelText('Preview stage 2'));
    await waitFor(() => expect(screen.getByTestId('stage-preview-1')).toHaveTextContent(
      'An earlier $sample picks new documents on each run, so input and output come from different samples.',
    ));

    // The $sample stage's own preview compares fine: its input is the collection.
    fireEvent.click(screen.getByLabelText('Preview stage 1'));
    await waitFor(() => expect(screen.getByTestId('stage-preview-0')).toBeInTheDocument());
    expect(screen.getByTestId('stage-preview-0')).not.toHaveTextContent('$sample');
  });

  it("links each stage to its operator's documentation", () => {
    renderAgg();
    addStage(1, '$group', '{ _id: null }');
    fireEvent.click(screen.getByLabelText('$group documentation'));
    expect(mockOpenUrl).toHaveBeenCalledWith('https://www.mongodb.com/docs/manual/reference/operator/aggregation/group/');
  });

  it("drops the old pipeline's previews when a saved pipeline replaces it (#555 review)", async () => {
    mockInvoke.mockImplementation((cmd: string) =>
      Promise.resolve(cmd === 'load_collection_queries'
        ? {
            saved: [{ id: 'sq-agg', name: 'By tier', query: { queryType: 'aggregate', pipeline: [{ $match: { tier: 'pro' } }] }, createdAt: '2026-11-01T00:00:00Z' }],
            history: [],
            default: null,
          }
        : undefined),
    );
    // Every preview run waits until the test lets it finish.
    const pending: Array<(rows: Record<string, unknown>[]) => void> = [];
    renderAgg(vi.fn(() => new Promise<Record<string, unknown>[]>(resolve => pending.push(resolve))));

    // A preview of the old first stage, still running.
    fireEvent.click(screen.getByLabelText('Preview stage 1'));
    await waitFor(() => expect(pending).toHaveLength(2));

    fireEvent.click(screen.getByText('Load query'));
    fireEvent.click(await screen.findByText('By tier'));
    await waitFor(() => expect(screen.getByTestId('pipeline-stage-0').querySelector('textarea')!.value).toContain('"tier"'));
    expect(screen.queryByTestId('stage-preview-0')).toBeNull();

    // The new first stage's own preview is not filled by the old run.
    fireEvent.click(screen.getByLabelText('Preview stage 1'));
    await waitFor(() => expect(pending).toHaveLength(4));
    pending[0]([{ name: 'Old input' }]);
    pending[1]([{ name: 'Old output' }]);
    await new Promise(r => setTimeout(r, 0));
    expect(screen.getByTestId('stage-preview-0')).not.toHaveTextContent('Old');
    pending[2]([{ name: 'Ada' }]);
    pending[3]([{ name: 'Ada', tier: 'pro' }]);
    await waitFor(() => expect(screen.getByTestId('stage-preview-output-0')).toHaveTextContent('"tier" : "pro"'));
  });

  it("does not show a loaded pipeline's preview under the stage that undo brings back (#578 review)", async () => {
    mockInvoke.mockImplementation((cmd: string) =>
      Promise.resolve(cmd === 'load_collection_queries'
        ? {
            saved: [{ id: 'sq-agg', name: 'By tier', query: { queryType: 'aggregate', pipeline: [{ $match: { tier: 'pro' } }] }, createdAt: '2026-11-01T00:00:00Z' }],
            history: [],
            default: null,
          }
        : undefined),
    );
    renderAgg(vi.fn().mockResolvedValue([{ name: 'Loaded pipeline doc' }]));

    fireEvent.click(screen.getByText('Load query'));
    fireEvent.click(await screen.findByText('By tier'));
    await waitFor(() => expect(screen.getByTestId('pipeline-stage-0').querySelector('textarea')!.value).toContain('"tier"'));
    fireEvent.click(screen.getByLabelText('Preview stage 1'));
    await waitFor(() => expect(screen.getByTestId('stage-preview-output-0')).toHaveTextContent('Loaded pipeline doc'));

    fireEvent.click(screen.getByLabelText('Undo pipeline change'));
    await waitFor(() => expect(screen.getByTestId('pipeline-stage-0').querySelector('textarea')!.value).not.toContain('"tier"'));
    expect(screen.queryByTestId('stage-preview-0')).toBeNull();
  });
});

describe('Visual query builder: date values', () => {
  const props = {
    connectionName: 'test-conn',
    databaseName: 'test-db',
    collectionName: 'test-coll',
    onExecute: vi.fn(),
    onExplain: vi.fn(),
    loading: false,
    availableFields: ['_id', 'signupDate', 'name'],
  };
  const filterInput = () => screen.getByTestId('query-filter-input') as HTMLInputElement;
  const openWith = (filter: string) => {
    const utils = render(<DocumentViewer {...props} />);
    fireEvent.change(filterInput(), { target: { value: filter } });
    fireEvent.click(screen.getByTestId('toggle-query-builder'));
    return utils;
  };
  const dateInput = (container: HTMLElement) =>
    container.querySelector('input[data-testid^="rule-date-"]') as HTMLInputElement | null;
  const textValue = (container: HTMLElement) => container.querySelector('input[data-testid^="rule-value-"]');
  // The instant a datetime-local input holds, read as UTC. Browsers shorten its
  // text (`00:00:00.000` shows as `00:00`), so the text itself is not compared.
  const shown = (container: HTMLElement) => new Date(`${dateInput(container)?.value}Z`).toISOString();

  it('shows an EJSON date under an operator as a date input, in UTC', () => {
    const { container } = openWith('{"signupDate": {"$gte": {"$date": "2024-01-01T00:00:00Z"}}}');

    expect((container.querySelector('select[data-testid^="rule-operator-"]') as HTMLSelectElement).value).toBe('$gte');
    expect(dateInput(container)?.type).toBe('datetime-local');
    expect(shown(container)).toBe('2024-01-01T00:00:00.000Z');
    expect(textValue(container)).toBeNull();
  });

  it('reads a date compared for equality as $eq, not as a "$date" operator', () => {
    const { container } = openWith('{"signupDate": {"$date": "2024-01-01T10:30:00.250Z"}}');

    expect((container.querySelector('select[data-testid^="rule-operator-"]') as HTMLSelectElement).value).toBe('$eq');
    expect(shown(container)).toBe('2024-01-01T10:30:00.250Z');
  });

  it('reads ISODate() from the query bar as a date', () => {
    const { container } = openWith('{ signupDate: { $lt: ISODate("2024-06-01") } }');

    expect(shown(container)).toBe('2024-06-01T00:00:00.000Z');
  });

  it('writes a picked date back to the query as an EJSON date', async () => {
    const { container } = openWith('{"signupDate": {"$gte": {"$date": "2024-01-01T00:00:00Z"}}}');

    fireEvent.change(dateInput(container)!, { target: { value: '2024-02-03T04:05:06.000' } });

    await waitFor(() =>
      expect(JSON.parse(filterInput().value)).toEqual({ signupDate: { $gte: { $date: '2024-02-03T04:05:06.000Z' } } }),
    );
  });

  it('turns a rule\'s value into a date with the calendar toggle, and back', async () => {
    const { container } = render(<DocumentViewer {...props} />);
    fireEvent.click(screen.getByTestId('toggle-query-builder'));
    fireEvent.change(container.querySelector('select[data-testid^="rule-field-"]')!, { target: { value: 'signupDate' } });

    fireEvent.click(screen.getByRole('button', { name: 'Date value (UTC)' }));
    fireEvent.change(dateInput(container)!, { target: { value: '2024-05-06T07:08' } });
    await waitFor(() =>
      expect(JSON.parse(filterInput().value)).toEqual({ signupDate: { $date: '2024-05-06T07:08:00.000Z' } }),
    );

    fireEvent.click(screen.getByRole('button', { name: 'Date value (UTC)' }));
    expect(dateInput(container)).toBeNull();
    expect(textValue(container)).not.toBeNull();
  });

  it('offers a date only for comparisons, and drops it for $in, $nin, $regex and $exists', async () => {
    const { container } = openWith('{"signupDate": {"$gte": {"$date": "2024-01-01T00:00:00Z"}}}');
    const operator = () => container.querySelector('select[data-testid^="rule-operator-"]') as HTMLSelectElement;

    for (const op of ['$in', '$nin', '$regex']) {
      fireEvent.change(operator(), { target: { value: op } });
      expect(dateInput(container)).toBeNull();
      expect(screen.queryByRole('button', { name: 'Date value (UTC)' })).toBeNull();
    }
    fireEvent.change(operator(), { target: { value: '$exists' } });
    fireEvent.change(operator(), { target: { value: '$eq' } });
    // Back on a comparison, the value is text again, not a date made of "true".
    expect(dateInput(container)).toBeNull();
    await waitFor(() => expect(filterInput().value).not.toContain('$date'));
  });

  it('keeps a date the date input cannot show, past year 9999, as text', () => {
    const { container } = openWith('{"signupDate": {"$gte": {"$date": {"$numberLong": "253402300800000"}}}}');

    expect(dateInput(container)).toBeNull();
    expect((textValue(container) as HTMLInputElement).value).toBe('{"$date":{"$numberLong":"253402300800000"}}');
  });
});

describe('DocumentViewer — a results cell sent to the query', () => {
  // Stands in for DataGrid's context menu, which reaches the query bar
  // through this context.
  const Sender: React.FC<{ action: CellQueryAction }> = ({ action }) => {
    const ctx = React.useContext(DocumentViewerContext);
    return (
      <button data-testid="send" disabled={!ctx?.addCellToQuery} onClick={() => ctx?.addCellToQuery?.(action)}>
        send
      </button>
    );
  };
  const onExecute = vi.fn();
  const renderWith = (action: CellQueryAction) =>
    render(
      <DocumentViewer
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="test-coll"
        onExecute={onExecute}
        onExplain={vi.fn()}
        loading={false}
      >
        <Sender action={action} />
      </DocumentViewer>
    );
  const filterText = () => (screen.getByTestId('query-filter-input') as HTMLInputElement).value;

  beforeEach(() => onExecute.mockClear());

  it('adds the condition to the filter already typed, without running it', () => {
    renderWith({ kind: 'filter', field: 'status', value: 'active' });
    fireEvent.change(screen.getByTestId('query-filter-input'), { target: { value: '{ age: { $gt: 21 } }' } });
    fireEvent.click(screen.getByTestId('send'));
    expect(parseQueryObject(filterText())).toEqual({ age: { $gt: 21 }, status: 'active' });
    expect(onExecute).not.toHaveBeenCalled();
  });

  it('adds to the _id search a bare ObjectId stands for', () => {
    renderWith({ kind: 'filter', field: 'status', value: 'active' });
    fireEvent.change(screen.getByTestId('query-filter-input'), { target: { value: '603d779f4f102e3a105c3120' } });
    fireEvent.click(screen.getByTestId('send'));
    expect(parseQueryObject(filterText())).toEqual({ _id: { $oid: '603d779f4f102e3a105c3120' }, status: 'active' });
  });

  it('leaves a bare ObjectId as typed when the _id search setting is off', () => {
    localStorage.setItem('mqlens.behavior', JSON.stringify({ defaultIdSearch: false }));
    try {
      renderWith({ kind: 'filter', field: 'status', value: 'active' });
      fireEvent.change(screen.getByTestId('query-filter-input'), { target: { value: '603d779f4f102e3a105c3120' } });
      fireEvent.click(screen.getByTestId('send'));
      expect(filterText()).toBe('603d779f4f102e3a105c3120');
    } finally {
      localStorage.removeItem('mqlens.behavior');
    }
  });

  it('leaves a filter it cannot parse as typed', () => {
    renderWith({ kind: 'exclude', field: 'status', value: 'active' });
    fireEvent.change(screen.getByTestId('query-filter-input'), { target: { value: '{ age: ' } });
    fireEvent.click(screen.getByTestId('send'));
    expect(filterText()).toBe('{ age: ');
  });

  it('opens the options row to show a projection or sort it filled in', () => {
    renderWith({ kind: 'project', field: 'address.city' });
    expect(screen.getByTestId('query-options-section')).toHaveClass('hidden');
    fireEvent.click(screen.getByTestId('send'));
    expect(screen.getByTestId('query-options-section')).not.toHaveClass('hidden');
    const projection = screen.getByTestId('projection-query-input') as HTMLInputElement;
    expect(parseQueryObject(projection.value)).toEqual({ 'address.city': 1 });
  });

  it('sends the projection it added even if the builder had switched projection off', async () => {
    renderWith({ kind: 'project', field: 'name' });
    // Switch projection off in the visual builder, then close the builder.
    fireEvent.click(screen.getByRole('button', { name: 'Visual Query Builder' }));
    const toggle = within(await screen.findByTestId('projection-card')).getByRole('checkbox');
    fireEvent.click(toggle);
    expect(toggle).not.toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: 'Visual Query Builder' }));

    fireEvent.click(screen.getByTestId('send'));
    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(onExecute).toHaveBeenCalledWith(expect.objectContaining({ projection: '{"name":1}' }));
  });

  it('replaces the sort', () => {
    renderWith({ kind: 'sortDesc', field: 'price' });
    fireEvent.click(screen.getByTestId('send'));
    const sort = screen.getByTestId('sort-query-input') as HTMLInputElement;
    expect(parseQueryObject(sort.value)).toEqual({ price: -1 });
  });
});

describe('DocumentViewer — Settings → Behavior', () => {
  const mockOnExecute = vi.fn();
  const mockOnExplain = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  const HEX = '64f1a2b3c4d5e6f708091a2b';
  const viewer = () => (
    <DocumentViewer
      connectionName="test-conn"
      databaseName="test-db"
      collectionName="test-coll"
      onExecute={mockOnExecute}
      onExplain={mockOnExplain}
      loading={false}
    />
  );

  it('runs a bare ObjectId as an _id search and rewrites the query field', async () => {
    render(viewer());
    const filterInput = screen.getByTestId('query-filter-input') as HTMLTextAreaElement;
    fireEvent.change(filterInput, { target: { value: HEX } });
    await waitFor(() => expect(screen.queryByText('Invalid query')).not.toBeInTheDocument());

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));

    expect(mockOnExecute).toHaveBeenCalledWith(
      expect.objectContaining({ filter: JSON.stringify({ _id: { $oid: HEX } }) }),
    );
    await waitFor(() => expect(filterInput.value).toBe(`{ _id: ObjectId("${HEX}") }`));
  });

  it('pins a bare ObjectId that was never run as the _id search it will run as', async () => {
    render(viewer());
    const filterInput = screen.getByTestId('query-filter-input') as HTMLTextAreaElement;
    // Quoted: read as plain query text this is a string, not a filter.
    fireEvent.change(filterInput, { target: { value: `"${HEX}"` } });
    await waitFor(() => expect(screen.queryByText('Invalid query')).not.toBeInTheDocument());

    fireEvent.click(screen.getByRole('button', { name: 'Set default query' }));
    fireEvent.click(await screen.findByTestId('set-default-item'));

    await waitFor(() => {
      const call = mockInvoke.mock.calls.find(([cmd]) => cmd === 'set_default_query');
      expect(call?.[1]).toMatchObject({ default: { queryType: 'find', filter: { _id: { $oid: HEX } } } });
    });
    expect(filterInput.value).toBe(`{ _id: ObjectId("${HEX}") }`);
  });

  it('rejects a bare ObjectId when the _id search setting is off', async () => {
    localStorage.setItem('mqlens.behavior', JSON.stringify({ defaultIdSearch: false }));
    render(viewer());
    fireEvent.change(screen.getByTestId('query-filter-input'), { target: { value: HEX } });
    await waitFor(() => expect(screen.getByText('Invalid query')).toBeInTheDocument());
    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(mockOnExecute).not.toHaveBeenCalled();
  });

  it('sends a hex string as an ObjectId for a field the schema types as objectId', async () => {
    mockInvoke.mockImplementation((cmd: string) =>
      cmd === 'analyze_schema'
        ? Promise.resolve(
            JSON.stringify({
              sampled: 1,
              fields: [
                { path: 'ownerId', types: [{ type: 'objectId', count: 1 }] },
                { path: 'token', types: [{ type: 'string', count: 1 }] },
              ],
            }),
          )
        : Promise.resolve(undefined),
    );
    // A namespace of its own: the sampled schema is cached per collection.
    render(
      <DocumentViewer
        connectionId="conn-oid"
        connectionName="test-conn"
        databaseName="test-db"
        collectionName="oid-coll"
        onExecute={mockOnExecute}
        onExplain={mockOnExplain}
        loading={false}
      />,
    );
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith('analyze_schema', expect.anything()));
    await act(async () => {});

    const filterInput = screen.getByTestId('query-filter-input') as HTMLTextAreaElement;
    fireEvent.change(filterInput, { target: { value: `{ ownerId: "${HEX}", token: "abc" }` } });
    fireEvent.click(screen.getByRole('button', { name: 'Run' }));

    expect(mockOnExecute).toHaveBeenCalledWith(
      expect.objectContaining({ filter: JSON.stringify({ ownerId: { $oid: HEX }, token: 'abc' }) }),
    );
    await waitFor(() => expect(filterInput.value).toBe(`{ ownerId: ObjectId("${HEX}"), token: "abc" }`));
  });

  it('uses the configured page size when the limit field is empty', () => {
    localStorage.setItem('mqlens.behavior', JSON.stringify({ pageSize: 200 }));
    render(viewer());
    const limit = screen.getByDisplayValue('50');
    fireEvent.change(limit, { target: { value: '' } });
    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(mockOnExecute).toHaveBeenCalledWith(expect.objectContaining({ limit: 200 }));
  });
});

describe('DocumentViewer collation', () => {
  const collation = { locale: 'en', strength: 2 };
  const setup = (queryMode: 'find' | 'aggregate') => {
    mockInvoke.mockReset().mockResolvedValue({ saved: [], history: [], default: null });
    const calls = {
      onExecute: vi.fn(),
      onExecuteAggregate: vi.fn(),
      onExplain: vi.fn().mockResolvedValue('{}'),
      onExplainAggregate: vi.fn().mockResolvedValue('{}'),
      onPreviewAggregate: vi.fn().mockResolvedValue([]),
      onOpenShell: vi.fn(),
      onBuilderStateChange: vi.fn(),
    };
    render(
      <DocumentViewer
        connectionName="c" databaseName="d" collectionName="people" loading={false} {...calls}
        initialBuilderState={{
          queryMode, filterQuery: '{n: "bob"}', sortQuery: '', projectionQuery: '', limit: '50', skip: '0',
          stages: [{ id: 's1', operator: '$match', content: '{n: "bob"}' }], collation,
        }}
      />,
    );
    return calls;
  };
  const press = (trigger: string, item: string) => {
    fireEvent.click(screen.getByRole('button', { name: trigger }));
    fireEvent.click(screen.getByRole('menuitem', { name: item }));
  };

  it('runs, explains and opens a find in mongosh with it', async () => {
    const calls = setup('find');
    expect(screen.getByTestId('collation-btn')).toHaveTextContent('en · 2');
    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(calls.onExecute).toHaveBeenCalledWith(expect.objectContaining({ filter: '{"n":"bob"}', collation }));
    press('Open query in...', 'Open in mongosh');
    expect(calls.onOpenShell.mock.calls[0][0]).toContain('.collation({"locale":"en","strength":2})');
    expect(calls.onBuilderStateChange).toHaveBeenLastCalledWith(expect.objectContaining({ collation }));
  });

  it('runs, previews and opens a pipeline in mongosh with it', async () => {
    const calls = setup('aggregate');
    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    expect(calls.onExecuteAggregate).toHaveBeenCalledWith([{ $match: { n: 'bob' } }], collation);
    press('Open query in...', 'Open in mongosh');
    expect(calls.onOpenShell.mock.calls[0][0]).toContain('{ collation: {"locale":"en","strength":2} }');
    fireEvent.click(screen.getByRole('button', { name: /^Preview.*1/ }));
    await waitFor(() => expect(calls.onPreviewAggregate).toHaveBeenCalledWith(expect.any(Array), collation));
  });

  it('saves it with the query, and loading a query without one clears it', async () => {
    expect(builderStateToQuery({
      queryMode: 'find', filterQuery: '', sortQuery: '', projectionQuery: '', limit: '5', skip: '0', stages: [], collation,
    }).collation).toEqual(collation);
    expect(builderStateToQuery({
      queryMode: 'aggregate', filterQuery: '', sortQuery: '', projectionQuery: '', limit: '5', skip: '0', stages: [], collation,
    }).collation).toEqual(collation);

    setup('find');
    mockInvoke.mockResolvedValue({
      saved: [], default: null,
      history: [
        { ranAt: '', query: { queryType: 'find', filter: { a: 1 } } },
        { ranAt: '', query: { queryType: 'aggregate', pipeline: [{ $match: {} }], collation: { locale: 'fr' } } },
      ],
    });
    act(() => { window.dispatchEvent(new Event('mqlens-queries-changed')); });
    fireEvent.click(screen.getByTestId('history-btn'));
    // The list says which entries compared strings differently.
    expect(await screen.findByTestId('history-item-1')).toHaveTextContent('fr');
    fireEvent.click(screen.getByTestId('history-item-0'));
    expect(screen.getByTestId('collation-btn')).not.toHaveTextContent('en');
    fireEvent.click(screen.getByTestId('history-item-1'));
    expect(screen.getByTestId('collation-btn')).toHaveTextContent('fr');
  });
});
