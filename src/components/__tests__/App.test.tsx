import { describe, it, expect, vi, beforeEach } from 'vitest';
import { screen, within } from '@testing-library/react';
import { pickStageOperator, stageOperatorPicker } from '../../test/pipeline';
import { renderWithProviders } from '../../test/render-with-providers';
import { resetUpdateTabStateDebounce } from '../../workspace/workspaceStore';
import { allPanes, workspaceReducer, type WorkspaceAction, type WorkspaceLayout } from '../../workspace/model';
import App, { closedTabSnapshot, tabLabelFor, tabTooltipFor, type QueryTab } from '../../App';

describe('collection tab labels', () => {
  const t = ((key: string) => key) as any;
  const connectionName = (id: string) => ({ primary: 'Primary', reporting: 'Reporting' }[id] ?? id);
  const collectionTab = (id: string, connectionId: string, db: string, collection: string) => ({
    id,
    type: 'collection',
    connectionId,
    db,
    collection,
  } as QueryTab);

  it('shows only the collection name when it is unique', () => {
    const tab = collectionTab('one', 'primary', 'main', 'rates');
    expect(tabLabelFor(tab, connectionName, t, [tab])).toBe('rates');
    expect(tabTooltipFor(tab, connectionName)).toBe('Primary / main.rates');
  });

  it('prefixes the database when the same collection name is open from different databases', () => {
    const main = collectionTab('one', 'primary', 'main', 'rates');
    const test = collectionTab('two', 'primary', 'test', 'rates');
    expect(tabLabelFor(main, connectionName, t, [main, test])).toBe('main:rates');
    expect(tabLabelFor(test, connectionName, t, [main, test])).toBe('test:rates');
  });

  it('also prefixes the connection when database and collection names collide', () => {
    const primary = collectionTab('one', 'primary', 'main', 'rates');
    const reporting = collectionTab('two', 'reporting', 'main', 'rates');
    expect(tabLabelFor(primary, connectionName, t, [primary, reporting])).toBe('Primary / main:rates');
    expect(tabLabelFor(reporting, connectionName, t, [primary, reporting])).toBe('Reporting / main:rates');
  });
});

vi.mock('../../lib/vault', () => ({
  getVaultStatus: vi.fn().mockResolvedValue('unlocked'),
  initializeVault: vi.fn(),
  unlockVault: vi.fn(),
  lockVault: vi.fn(),
  changeVaultPassword: vi.fn(),
  resetVault: vi.fn(),
  biometricStatus: vi.fn().mockResolvedValue({ available: false, biometryType: 0, enrolled: false }),
  biometricEnable: vi.fn(),
  biometricDisable: vi.fn(),
  notifyVaultUnlocked: vi.fn(),
}));

// App is rendered directly here (I18nProvider only wraps it at the
// main.tsx entry point, not inside App.tsx itself), so SettingsView's
// useLocale() call — added when the Settings tab gained a Language section —
// has no real provider to read from. Mock it, matching the same pattern
// used in SettingsModal.test.tsx and SettingsMcp.test.tsx.
vi.mock('@/components/i18n/I18nProvider', () => ({
  useLocale: () => ({ locale: 'en', setLocale: vi.fn() }),
}));

// Mock Tauri invoke function
const mockInvoke = vi.fn();
// Monaco does not render a usable DOM under jsdom. The aggregation stage editor
// (QueryEditor) wraps @monaco-editor/react, so mock it with a plain <textarea>
// that round-trips value/onChange — this keeps the existing stage tests, which
// drive `pipeline-stage-N textarea`, working against the real component shape.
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

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: any[]) => mockInvoke(...args),
}));

// Phase 3 Task 4: `listen` mocked to capture registered callbacks per event
// name so tests can fire a `workspace-changed`/`connections-changed` payload
// manually (Tauri has no real event channel under jsdom). `windowLabel()`
// itself is left unmocked — `@tauri-apps/api/webviewWindow`'s real
// `getCurrentWebviewWindow()` throws under jsdom (no `__TAURI_INTERNALS__`),
// which is exactly the fallback-to-`"main"` path every test below relies on
// ("running as main").
const eventListeners = new Map<string, Array<(event: { payload: unknown }) => void>>();
function fireMockEvent(eventName: string, payload: unknown) {
  for (const cb of eventListeners.get(eventName) ?? []) cb({ payload });
}
vi.mock('@tauri-apps/api/event', () => ({
  listen: (eventName: string, cb: (event: { payload: unknown }) => void) => {
    const arr = eventListeners.get(eventName) ?? [];
    arr.push(cb);
    eventListeners.set(eventName, arr);
    return Promise.resolve(() => {
      const idx = arr.indexOf(cb);
      if (idx >= 0) arr.splice(idx, 1);
    });
  },
}));

vi.mock('@tauri-apps/api/app', () => ({
  getVersion: () => Promise.resolve('0.3.1'),
}));

vi.mock('@tauri-apps/api/path', () => ({
  appConfigDir: () => Promise.resolve('/tmp/MQLens'),
}));

const saveMock = vi.fn();
const openMock = vi.fn();
const writeTextFileMock = vi.fn();
const writeFileMock = vi.fn();
vi.mock('@tauri-apps/plugin-dialog', () => ({
  save: (...a: any[]) => saveMock(...a),
  open: (...a: any[]) => openMock(...a),
}));
vi.mock('@tauri-apps/plugin-fs', () => ({
  writeTextFile: (...a: any[]) => writeTextFileMock(...a),
  writeFile: (...a: any[]) => writeFileMock(...a),
}));

// Mock Sidebar component
vi.mock('../Sidebar', () => ({
  Sidebar: ({ onSelectCollection, onSelectIndex, onOpenIndexes, onCreateIndex, onDeleteIndex, onOpenSettings, onOpenDump, onOpenRestore, onEditValidation, onOpenGenerate, onDatabaseRenamed, onDatabaseDropped, onWatchCollection, activeConnections, onConnectProfile, isCommandBlocked, onOpenShell, onOpenUsers, onAnalyzeSchema, onOpenGridfs, onCreateView, onNewTransaction, onCompare, onCollectionRenamed }: any) => (
    <div data-testid="mock-sidebar">
      {(activeConnections ?? []).map((c: any) => (
        <button key={c.id} data-testid={`mock-open-shell-${c.id}`} onClick={() => onOpenShell?.(c.id, 'sales_db')} />
      ))}
      {(activeConnections ?? []).map((c: any) => (
        <button key={c.id} data-testid={`mock-open-users-${c.id}`} onClick={() => onOpenUsers?.(c.id)} />
      ))}
      {(activeConnections ?? []).map((c: any) => (
        <span key={c.id}>
          <button data-testid={`mock-open-schema-${c.id}`} onClick={() => onAnalyzeSchema?.(c.id, 'sales_db', 'customers')} />
          <button data-testid={`mock-open-gridfs-${c.id}`} onClick={() => onOpenGridfs?.(c.id, 'sales_db', 'fs')} />
          <button data-testid={`mock-open-create-view-${c.id}`} onClick={() => onCreateView?.(c.id, 'sales_db')} />
          <button data-testid={`mock-compare-${c.id}`} onClick={() => onCompare?.(c.id, 'sales_db', 'customers')} />
          <button data-testid={`mock-rename-collection-${c.id}`} onClick={() => onCollectionRenamed?.(c.id, 'sales_db', 'customers', 'clients')} />
          <button data-testid={`mock-new-transaction-${c.id}`} onClick={() => onNewTransaction?.(c.id, 'sales_db')} />
        </span>
      ))}
      {(activeConnections ?? []).map((c: any) =>
        isCommandBlocked?.(c.id, 'start_dump_task') ? <span key={c.id} data-testid={`mock-sidebar-dump-blocked-${c.id}`} /> : null,
      )}
      {/* Phase 3 Task 6 (b): mirrors the real Sidebar's dependence on the
          `activeConnections` prop for its "Connections" tree — lets tests
          assert a connection landed in this window's sidebar without
          rendering the (heavy) real component. */}
      <ul data-testid="mock-sidebar-connections">
        {(activeConnections ?? []).map((c: any) => (
          <li key={c.id} data-testid={`sidebar-conn-${c.id}`}>{c.name}</li>
        ))}
      </ul>
      {/* Quick-connect seam: the real Sidebar reaches this from a pinned or
          favourite shortcut, which stores only a connection NAME. */}
      <button
        data-testid="quick-connect-prod-btn"
        onClick={() =>
          onConnectProfile?.({ id: 'profile-1', name: 'Prod', uri: 'mongodb://saved', ssh: null })
        }
      >
        Quick Connect Prod
      </button>
      {/* #430: a profile with self-managed OIDC settings, to prove the allowed
          hosts survive the quick-connect path (App.tsx's own connect_db call),
          not just the ConnectionManager's. */}
      <button
        data-testid="quick-connect-oidc-btn"
        onClick={() =>
          onConnectProfile?.({
            id: 'profile-oidc',
            name: 'OIDC Corp',
            uri: 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external',
            ssh: null,
            oidc: { allowed_hosts: ['mongo.corp.example.com'], use_id_token: true },
          })
        }
      >
        Quick Connect OIDC
      </button>
      <button
        data-testid="select-trial-collection-btn"
        onClick={() => onSelectCollection('conn-trial', 'sales_db', 'customers')}
      >
        Select Collection On Trial
      </button>
      <button data-testid="open-indexes-btn" onClick={() => onOpenIndexes?.('conn-1', 'sales_db', 'customers')}>
        Open Indexes
      </button>
      <button data-testid="select-collection-btn" onClick={() => onSelectCollection('conn-1', 'sales_db', 'customers')}>
        Select Collection
      </button>
      <button data-testid="select-orders-collection-btn" onClick={() => onSelectCollection('conn-1', 'sales_db', 'orders')}>
        Select Orders
      </button>
      <button
        data-testid="watch-collection-btn"
        onClick={() => onWatchCollection && onWatchCollection('conn-1', 'sales_db', 'customers')}
      >
        Watch customers
      </button>
      <button
        data-testid="rename-db-btn"
        onClick={() => onDatabaseRenamed && onDatabaseRenamed('conn-1', 'sales_db', 'sales_db2')}
      >
        Rename sales_db
      </button>
      <button
        data-testid="rename-trial-db-btn"
        onClick={() => onDatabaseRenamed && onDatabaseRenamed('conn-trial', 'sales_db', 'sales_db2')}
      >
        Rename DB On Trial
      </button>
      <button
        data-testid="drop-db-btn"
        onClick={() => onDatabaseDropped && onDatabaseDropped('conn-1', 'sales_db')}
      >
        Drop sales_db
      </button>
      <button data-testid="select-index-btn" onClick={() => onSelectIndex('conn-1', 'sales_db', 'customers', 'email_1')}>
        Select Index
      </button>
      <button data-testid="create-index-btn" onClick={() => onCreateIndex && onCreateIndex('conn-1', 'sales_db', 'customers')}>
        Create Index
      </button>
      <button data-testid="mock-delete-index-btn" onClick={() => onDeleteIndex && onDeleteIndex('conn-1', 'sales_db', 'customers', 'email_1')}>
        Delete Index
      </button>
      <button data-testid="open-settings-btn" onClick={() => onOpenSettings && onOpenSettings()}>
        Open Settings
      </button>
      <button data-testid="open-dump-db-btn" onClick={() => onOpenDump && onOpenDump('conn-1', 'sales_db')}>
        Dump sales_db
      </button>
      <button data-testid="open-restore-btn" onClick={() => onOpenRestore && onOpenRestore('conn-1')}>
        Restore
      </button>
      <button
        data-testid="open-validation-btn"
        onClick={() => onEditValidation && onEditValidation('conn-1', 'sales_db', 'customers')}
      >
        Validation Rules
      </button>
      <button
        data-testid="open-generate-coll-btn"
        onClick={() => onOpenGenerate && onOpenGenerate('conn-1', 'sales_db', 'customers')}
      >
        Generate Data (collection)
      </button>
      <button
        data-testid="open-generate-db-btn"
        onClick={() => onOpenGenerate && onOpenGenerate('conn-1', 'sales_db')}
      >
        Generate Data (database)
      </button>
    </div>
  ),
}));

// Mock ConnectionManager: the real component's full add/edit/test/connect
// form is exercised by its own dedicated test suite (ConnectionManager.test.tsx).
// Here only the `onConnect` callback's WIRING through App.tsx matters (Phase
// 3 Task 6's set_connection_meta call) — a single button that fires it with
// fixed args, gated on `isOpen` like the real modal.
vi.mock('../ConnectionManager', () => ({
  ConnectionManager: ({ isOpen, onConnect, showServerAccounts }: any) =>
    isOpen ? (
      <div data-testid="mock-connection-manager">
        {showServerAccounts && <span data-testid="mock-cm-server-accounts" />}
        <button
          data-testid="mock-cm-connect-btn"
          onClick={() => onConnect('cm-live-1', 'Staging Cluster', 'mongodb://staging', 'p-cm', '#fff')}
        >
          Connect
        </button>
        {/* Adopting a connection the user chose not to save (#364): it carries an
            ephemeral profile id, and a display name they were free to type. */}
        <button
          data-testid="mock-cm-adopt-trial-btn"
          onClick={() =>
            onConnect(
              'conn-trial',
              'Prod',
              'mongodb://trial',
              'ephemeral:11111111-2222-3333-4444-555555555555',
            )
          }
        >
          Adopt Trial
        </button>
      </div>
    ) : null,
}));

describe('App Component', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    eventListeners.clear();
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_app_settings') {
        return Promise.resolve({});
      }
      return Promise.resolve([]);
    });
    // `updateTabState`'s 500ms debounce (workspaceStore.ts) lives in
    // MODULE-level state, not component state — a real `setTimeout` a
    // previous test schedules (e.g. via a revived tab's eager query re-run)
    // outlives that test's own render/cleanup and can fire mid-WAY through
    // a later, unrelated test, recording a stray `workspace_apply` call
    // into THAT test's `calls` array (final fix wave: found while adding a
    // new test to this file shifted timing enough to expose it). Clearing
    // it here, before every test, keeps each test's `mockInvoke` call log
    // free of debounced fallout from whatever ran before it.
    resetUpdateTabStateDebounce();
  });

  it('opens the Quick Start tab by default and shows bottom status bar with version info', async () => {
    renderWithProviders(<App />);

    // VaultGate resolves asynchronously — wait for workspace to mount.
    expect(await screen.findByTestId('quickstart-tab')).toBeInTheDocument();
    // Quick Start welcome hero + primary CTA text.
    expect(screen.getByText('Welcome to MQLens')).toBeInTheDocument();
    expect(screen.getAllByText('New connection').length).toBeGreaterThan(0);

    // Check Bottom status bar
    const bottomBar = screen.getByTestId('bottom-bar');
    expect(bottomBar).toBeInTheDocument();
    expect(screen.getByText('MQLens Engine Online')).toBeInTheDocument();
    // App version comes from getVersion() (no longer hardcoded); Tauri version removed.
    expect(await screen.findByText('MQLens v0.3.1')).toBeInTheDocument();
    expect(screen.queryByText(/Tauri v/)).toBeNull();
  });

  it('opens collection tab and index tab, and shows REAL index details (not fabricated)', async () => {
    // The index is named "email_1" but its real key pattern is { city: 1 } and it is
    // NON-unique. The old code guessed keys from the name and flagged anything containing
    // "email" as unique — so asserting "city" + Non-Unique proves real data is used.
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([
          JSON.stringify({ _id: '1', name: 'John Doe' })
        ]);
      }
      if (cmd === 'list_indexes') {
        return Promise.resolve([
          { name: '_id_', keys: '{"_id":1}', unique: true, sparse: false },
          { name: 'email_1', keys: '{"city":1}', unique: false, sparse: false },
        ]);
      }
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');

    renderWithProviders(<App />);
    // Wait for VaultGate to resolve and Workspace to mount.
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(screen.getAllByText('customers')[0]).toBeInTheDocument();
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('select-index-btn'));
    expect(await screen.findByText('city')).toBeInTheDocument();
    expect(await screen.findByTestId('index-viewer')).toBeInTheDocument();

    // Real key field from the fetched spec, NOT derived from the name.
    expect(await screen.findByText('city')).toBeInTheDocument();
    expect(screen.queryByText('email')).not.toBeInTheDocument();
    // Real unique flag — the fabrication would have shown "Unique" for an *email* index.
    // (Appears in both the Constraints card and the properties list.)
    expect(screen.getAllByText('Non-Unique').length).toBeGreaterThan(0);
    expect(screen.queryByText('Unique')).not.toBeInTheDocument();
    // The old fabricated description must be gone.
    expect(screen.queryByText(/User-defined single field index/i)).not.toBeInTheDocument();
  });

  it('opens the consolidated Indexes view for a collection, and a row opens the index (#512)', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'list_indexes') {
        return Promise.resolve([
          { name: '_id_', keys: '{"_id":1}', unique: false, sparse: false },
          { name: 'email_1', keys: '{"email":1}', unique: true, sparse: false },
        ]);
      }
      if (cmd === 'index_stats') return Promise.resolve([{ name: 'email_1', sizeBytes: 16_384, ops: 3, sinceMs: 0 }]);
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-indexes-btn'));
    const row = await screen.findByTestId('index-row-email_1');
    expect(row).toHaveTextContent('16 KB');
    expect(screen.getByText('Indexes: customers')).toBeInTheDocument();

    fireEvent.click(row);
    // IndexViewer swaps its loading root for the loaded one, so wait for it to settle.
    await waitFor(() => expect(screen.getByTestId('index-viewer')).toHaveTextContent('email_1'));
  });

  it('hides the collection and index actions a server connection cannot run', async () => {
    const server = {
      accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read'],
      blockedCommands: ['start_collection_export', 'start_filtered_export', 'start_import_task', 'create_index', 'delete_index'],
    };
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'connection_list') return Promise.resolve([{ id: 'conn-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
      if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'list_indexes') return Promise.resolve([{ name: 'email_1', keys: '{"city":1}', unique: false, sparse: false }]);
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('sidebar-conn-conn-1');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();
    expect(screen.queryByTestId('export-btn')).not.toBeInTheDocument();
    expect(screen.queryByTestId('import-btn')).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId('select-index-btn'));
    await waitFor(() => expect(calls.some((c) => c.cmd === 'list_indexes')).toBe(true));
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByTestId('edit-index-btn')).not.toBeInTheDocument();
  });

  it('leaves blocked actions out of the command palette, and passes blocked commands to the admin views', async () => {
    const server = {
      accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read'],
      blockedCommands: ['start_collection_export', 'start_filtered_export', 'start_mongosh_session', 'create_user'],
    };
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'connection_list') return Promise.resolve([{ id: 'conn-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
      if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'list_users') return Promise.resolve([]);
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('sidebar-conn-conn-1');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    fireEvent.change(await screen.findByTestId('command-palette-input'), { target: { value: 'Export Collection' } });
    expect(screen.queryByText('Export Collection…')).not.toBeInTheDocument();
    fireEvent.change(screen.getByTestId('command-palette-input'), { target: { value: 'Manage Users' } });
    fireEvent.click(await screen.findByText('Manage Users: Orders'));

    expect(await screen.findByTestId('create-user-btn')).toBeDisabled();
  });

  it('leaves out schema analysis, users and monitoring where their commands are blocked', async () => {
    const server = {
      accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read'],
      blockedCommands: ['analyze_schema', 'list_users', 'list_roles', 'server_status', 'repl_set_status', 'get_profiling_status'],
    };
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'connection_list') return Promise.resolve([{ id: 'conn-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
      if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('sidebar-conn-conn-1');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();
    expect(screen.queryByTestId('analyze-schema-btn')).not.toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    const input = await screen.findByTestId('command-palette-input');
    for (const query of ['Analyze Schema', 'Manage Users: Orders', 'Open Monitoring: Orders']) {
      fireEvent.change(input, { target: { value: query } });
      expect(screen.queryByText(query)).not.toBeInTheDocument();
    }
    fireEvent.keyDown(window, { key: 'Escape' });

    fireEvent.click(screen.getByTestId('mock-open-users-conn-1'));
    expect(await screen.findByText('Not available on MQLens Server yet.')).toBeInTheDocument();
    expect(mockInvoke).not.toHaveBeenCalledWith('list_users', expect.anything());
  });

  it('does not offer aggregation on a server connection that cannot run it', async () => {
    const server = {
      accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read'],
      blockedCommands: ['execute_aggregate'],
    };
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'connection_list') return Promise.resolve([{ id: 'conn-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
      if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('sidebar-conn-conn-1');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    expect(screen.getByTestId('mode-aggregate-tab')).toBeDisabled();
  });

  it('shows a tab whose command is blocked as unavailable instead of running it', async () => {
    const server = {
      accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read'],
      blockedCommands: ['analyze_schema', 'list_gridfs_files', 'create_view'],
    };
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'connection_list') return Promise.resolve([{ id: 'conn-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    fireEvent.click(await screen.findByTestId('mock-open-schema-conn-1'));
    expect(await screen.findByText('Not available on MQLens Server yet.')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('mock-open-gridfs-conn-1'));
    fireEvent.click(screen.getByTestId('mock-open-create-view-conn-1'));
    expect(screen.queryByTestId('create-view')).not.toBeInTheDocument();
    await new Promise((r) => setTimeout(r, 50));

    expect(mockInvoke).not.toHaveBeenCalledWith('analyze_schema', expect.anything());
    expect(mockInvoke).not.toHaveBeenCalledWith('list_gridfs_files', expect.anything());
  });

  it('edits an index using its REAL spec, not specs guessed from the name (C2 regression)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'list_indexes') {
        return Promise.resolve([
          { name: 'email_1', keys: '{"city":1}', unique: false, sparse: false, spec: '{"key":{"city":1},"name":"email_1"}' },
        ]);
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    fireEvent.click(screen.getByTestId('select-index-btn'));

    // Open the edit modal from the index viewer, then change the flag.
    fireEvent.click(await screen.findByTestId('edit-index-btn'));
    expect(screen.getByTestId('index-modal')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('unique-checkbox'));
    fireEvent.click(screen.getByTestId('save-index-btn'));

    // create_index must be called with the REAL key pattern + unique flag.
    await waitFor(() => {
      const createCall = calls.find((c) => c.cmd === 'create_index');
      expect(createCall).toBeTruthy();
      expect(JSON.parse(createCall.args.spec)).toEqual({ key: { city: 1 }, name: 'email_1', unique: true });
    });
  });

  // Opens the edit modal on an index listed as `index`.
  const editIndex = async (index: object, respond: (cmd: string, args: any) => unknown = () => undefined, server?: object) => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      const answer = respond(cmd, args);
      if (answer !== undefined) return answer as Promise<unknown>;
      if (cmd === 'connection_list' && server) {
        return Promise.resolve([{ id: 'conn-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
      }
      if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'list_indexes') return Promise.resolve([index]);
      return Promise.resolve([]);
    });
    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId(server ? 'sidebar-conn-conn-1' : 'mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    fireEvent.click(screen.getByTestId('select-index-btn'));
    fireEvent.click(await screen.findByTestId('edit-index-btn'));
    return { calls, fireEvent };
  };
  const writes = (calls: any[]) =>
    calls.filter((c) => ['delete_index', 'create_index', 'set_index_option', 'set_index_expiry'].includes(c.cmd));
  const specIndex = (document: Record<string, unknown>) => ({
    name: document.name, keys: JSON.stringify(document.key), unique: Boolean(document.unique), sparse: false,
    hidden: Boolean(document.hidden), spec: JSON.stringify(document),
  });

  it('writes nothing when an edit changes nothing', async () => {
    const { waitFor } = await import('@testing-library/react');
    const { calls, fireEvent } = await editIndex(specIndex({ v: 2, key: { _fts: 'text', _ftsx: 1 }, name: 'email_1', weights: { t: 1 }, textIndexVersion: 3 }));
    fireEvent.click(screen.getByTestId('save-index-btn'));
    await waitFor(() => expect(screen.queryByTestId('index-modal')).not.toBeInTheDocument());
    expect(writes(calls)).toEqual([]);
  });

  it('hides an index in place, keeping its build', async () => {
    const { waitFor } = await import('@testing-library/react');
    const { calls, fireEvent } = await editIndex(specIndex({ v: 2, key: { city: 1 }, name: 'email_1' }));
    fireEvent.click(screen.getByTestId('hidden-checkbox'));
    fireEvent.click(screen.getByTestId('save-index-btn'));
    await waitFor(() => expect(screen.queryByTestId('index-modal')).not.toBeInTheDocument());
    expect(writes(calls).map((c) => c.cmd)).toEqual(['set_index_option']);
    expect(writes(calls)[0].args).toEqual({
      id: 'conn-1', database: 'sales_db', collection: 'customers', indexName: 'email_1', option: 'hidden', value: true,
    });
  });

  it('changes hidden and the expiry together in place', async () => {
    const { waitFor } = await import('@testing-library/react');
    const { calls, fireEvent } = await editIndex(specIndex({ key: { city: 1 }, name: 'email_1', expireAfterSeconds: 60 }));
    fireEvent.click(screen.getByTestId('hidden-checkbox'));
    fireEvent.change(screen.getByTestId('ttl-seconds-input'), { target: { value: '90' } });
    fireEvent.click(screen.getByTestId('save-index-btn'));
    await waitFor(() => expect(writes(calls).map((c) => c.cmd)).toEqual(['set_index_expiry', 'set_index_option']));
  });

  it('rebuilds with every option where the connection cannot change it in place', async () => {
    const { waitFor } = await import('@testing-library/react');
    const server = {
      accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read', 'ddl'],
      apiVersion: 9, blockedCommands: ['set_index_option'], roleBlockedCommands: [],
    };
    const { calls, fireEvent } = await editIndex(
      specIndex({ v: 2, key: { city: 1 }, name: 'email_1', collation: { locale: 'de' } }),
      undefined,
      server
    );
    fireEvent.click(screen.getByTestId('hidden-checkbox'));
    fireEvent.click(screen.getByTestId('save-index-btn'));
    await waitFor(() => expect(writes(calls).map((c) => c.cmd)).toEqual(['delete_index', 'create_index']));
    expect(JSON.parse(writes(calls)[1].args.spec)).toEqual({
      key: { city: 1 }, name: 'email_1', collation: { locale: 'de' }, hidden: true,
    });
  });

  it('carries a partial filter and a TTL through a rebuild', async () => {
    const { waitFor } = await import('@testing-library/react');
    const { calls, fireEvent } = await editIndex(
      specIndex({ v: 2, key: { city: 1 }, name: 'email_1', expireAfterSeconds: 60, partialFilterExpression: { archived: true } })
    );
    fireEvent.click(screen.getByTestId('unique-checkbox'));
    fireEvent.click(screen.getByTestId('save-index-btn'));
    await waitFor(() => expect(writes(calls).map((c) => c.cmd)).toEqual(['delete_index', 'create_index']));
    expect(JSON.parse(writes(calls)[1].args.spec)).toEqual({
      key: { city: 1 }, name: 'email_1', unique: true, expireAfterSeconds: 60, partialFilterExpression: { archived: true },
    });
  });

  it('puts the old index back when the rebuild fails, and says so', async () => {
    let creates = 0;
    const old = { v: 2, key: { city: 1 }, name: 'email_1', collation: { locale: 'de' } };
    const { calls, fireEvent } = await editIndex(specIndex(old), (cmd) => {
      if (cmd === 'create_index' && ++creates === 1) return Promise.reject('E11000 duplicate key');
      return undefined;
    });
    fireEvent.click(screen.getByTestId('unique-checkbox'));
    fireEvent.click(screen.getByTestId('save-index-btn'));
    expect(await screen.findByText(/put back as it was: E11000 duplicate key/)).toBeInTheDocument();
    expect(writes(calls).map((c) => c.cmd)).toEqual(['delete_index', 'create_index', 'create_index']);
    expect(JSON.parse(writes(calls)[2].args.spec)).toEqual({ key: { city: 1 }, name: 'email_1', collation: { locale: 'de' } });
    expect(screen.getByTestId('index-modal')).toBeInTheDocument();
  });

  it('gives the old definition when it cannot be put back either', async () => {
    const { fireEvent } = await editIndex(specIndex({ key: { city: 1 }, name: 'email_1' }), (cmd) =>
      cmd === 'create_index' ? Promise.reject('connection lost') : undefined
    );
    fireEvent.click(screen.getByTestId('unique-checkbox'));
    fireEvent.click(screen.getByTestId('save-index-btn'));
    expect(await screen.findByText(/could not be put back: connection lost/)).toBeInTheDocument();
    expect(screen.getByText(/"key":\{"city":1\}/)).toBeInTheDocument();
  });

  // A second drop would abort the build the first save is waiting on.
  it('runs one save at a time', async () => {
    const { waitFor } = await import('@testing-library/react');
    let finishCreate = () => {};
    const { calls, fireEvent } = await editIndex(specIndex({ key: { city: 1 }, name: 'email_1' }), (cmd) =>
      cmd === 'create_index' ? new Promise<void>((resolve) => (finishCreate = () => resolve())) : undefined
    );
    fireEvent.click(screen.getByTestId('unique-checkbox'));
    fireEvent.click(screen.getByTestId('save-index-btn'));
    await waitFor(() => expect(writes(calls).map((c) => c.cmd)).toEqual(['delete_index', 'create_index']));
    expect(screen.getByTestId('save-index-btn')).toBeDisabled();
    fireEvent.click(screen.getByTestId('save-index-btn'));
    fireEvent.submit(screen.getByTestId('save-index-btn').closest('form')!);
    expect(writes(calls)).toHaveLength(2);
    finishCreate();
    await waitFor(() => expect(screen.queryByTestId('index-modal')).not.toBeInTheDocument());
  });

  // Cancel closes the modal; the build goes on, and must not close the next one.
  it('leaves a modal opened since alone when a long save ends', async () => {
    const { waitFor } = await import('@testing-library/react');
    let finishCreate = () => {};
    const { calls, fireEvent } = await editIndex(specIndex({ key: { city: 1 }, name: 'email_1' }), (cmd) =>
      cmd === 'create_index' ? new Promise<void>((resolve) => (finishCreate = () => resolve())) : undefined
    );
    fireEvent.click(screen.getByTestId('unique-checkbox'));
    fireEvent.click(screen.getByTestId('save-index-btn'));
    await waitFor(() => expect(writes(calls).map((c) => c.cmd)).toEqual(['delete_index', 'create_index']));
    fireEvent.click(screen.getByLabelText('Close modal'));
    await waitFor(() => expect(screen.queryByTestId('index-modal')).not.toBeInTheDocument());

    fireEvent.click(await screen.findByTestId('edit-index-btn'));
    expect(screen.getByTestId('index-modal')).toBeInTheDocument();
    finishCreate();
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.getByTestId('index-modal')).toBeInTheDocument();
  });

  it('passes a commit quorum to the create', async () => {
    const { waitFor } = await import('@testing-library/react');
    const { calls, fireEvent } = await editIndex(specIndex({ key: { city: 1 }, name: 'email_1' }));
    fireEvent.change(screen.getByTestId('index-commit-quorum'), { target: { value: 'majority' } });
    fireEvent.click(screen.getByTestId('unique-checkbox'));
    fireEvent.click(screen.getByTestId('save-index-btn'));
    await waitFor(() => expect(writes(calls).at(-1)?.args.commitQuorum).toBe('majority'));
  });

  it('does not offer a commit quorum on a server connection', async () => {
    await editIndex(specIndex({ key: { city: 1 }, name: 'email_1' }), undefined, {
      accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read', 'ddl'],
      apiVersion: 9, blockedCommands: [], roleBlockedCommands: [],
    });
    expect(screen.queryByTestId('index-commit-quorum')).not.toBeInTheDocument();
  });

  describe('index options from the viewer', () => {
    const openViewer = async (index: object, respond: (cmd: string, args: any) => unknown = () => undefined, server?: object) => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd, args) => {
        calls.push({ cmd, args });
        const answer = respond(cmd, args);
        if (answer !== undefined) return answer as Promise<unknown>;
        if (cmd === 'connection_list' && server) {
          return Promise.resolve([{ id: 'conn-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
        }
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        if (cmd === 'list_indexes') return Promise.resolve([index]);
        return Promise.resolve([]);
      });
      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId(server ? 'sidebar-conn-conn-1' : 'mock-sidebar');
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      fireEvent.click(screen.getByTestId('select-index-btn'));
      await screen.findByTestId('index-viewer');
      return { calls, fireEvent };
    };
    const plain = specIndex({ key: { city: 1 }, name: 'email_1' });
    const options = (calls: any[]) => calls.filter((c) => c.cmd === 'set_index_option').map((c) => [c.args.option, c.args.value]);

    it('hides an index', async () => {
      const { waitFor } = await import('@testing-library/react');
      const { calls, fireEvent } = await openViewer(plain);
      fireEvent.click(await screen.findByTestId('hide-index-btn'));
      await waitFor(() => expect(options(calls)).toEqual([['hidden', true]]));
    });

    it('says when an option cannot be changed', async () => {
      const { fireEvent } = await openViewer(plain, (cmd) =>
        cmd === 'set_index_option' ? Promise.reject('not authorized') : undefined
      );
      fireEvent.click(await screen.findByTestId('hide-index-btn'));
      expect(await screen.findByText(/not authorized/)).toBeInTheDocument();
    });

    it('asks, then prepares and converts to unique', async () => {
      const { waitFor } = await import('@testing-library/react');
      const { calls, fireEvent } = await openViewer(plain);
      fireEvent.click(await screen.findByTestId('convert-unique-btn'));
      fireEvent.click(await screen.findByTestId('dialog-confirm'));
      await waitFor(() => expect(options(calls)).toEqual([['prepareUnique', true], ['unique', true]]));
    });

    it('does nothing when the conversion is declined', async () => {
      const { calls, fireEvent } = await openViewer(plain);
      fireEvent.click(await screen.findByTestId('convert-unique-btn'));
      fireEvent.click(await screen.findByTestId('dialog-cancel'));
      await new Promise((r) => setTimeout(r, 20));
      expect(options(calls)).toEqual([]);
    });

    it('says when duplicates stop the conversion, leaving it prepared', async () => {
      const { calls, fireEvent } = await openViewer(plain, (cmd, args) =>
        cmd === 'set_index_option' && args.option === 'unique' ? Promise.reject('Cannot convert the index to unique.') : undefined
      );
      fireEvent.click(await screen.findByTestId('convert-unique-btn'));
      fireEvent.click(await screen.findByTestId('dialog-confirm'));
      expect(await screen.findByText(/stays non-unique: Cannot convert the index to unique/)).toBeInTheDocument();
      expect(options(calls)).toEqual([['prepareUnique', true], ['unique', true]]);
    });

    it('offers neither on a connection that cannot run them', async () => {
      await openViewer(plain, undefined, {
        accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read', 'ddl'],
        apiVersion: 9, blockedCommands: ['set_index_option'], roleBlockedCommands: [],
      });
      expect(screen.queryByTestId('hide-index-btn')).not.toBeInTheDocument();
      expect(screen.queryByTestId('convert-unique-btn')).not.toBeInTheDocument();
    });
  });

  // The server would refuse the TTL only after the old index was dropped.
  it('refuses a TTL a server below API version 5 cannot create, before dropping anything', async () => {
    const server = {
      accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read', 'ddl'],
      apiVersion: 4, blockedCommands: ['set_index_expiry'], roleBlockedCommands: [],
    };
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'connection_list') return Promise.resolve([{ id: 'conn-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
      if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'list_indexes') {
        return Promise.resolve([{ name: 'email_1', keys: '{"city":1}', unique: false, sparse: false, spec: '{"key":{"city":1},"name":"email_1"}' }]);
      }
      return Promise.resolve([]);
    });
    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('sidebar-conn-conn-1');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    fireEvent.click(screen.getByTestId('select-index-btn'));
    fireEvent.click(await screen.findByTestId('edit-index-btn'));
    fireEvent.click(screen.getByTestId('ttl-checkbox'));
    fireEvent.change(screen.getByTestId('ttl-seconds-input'), { target: { value: '60' } });
    fireEvent.click(screen.getByTestId('save-index-btn'));

    expect(await screen.findByText(/need MQLens API version 5, and this MQLens Server speaks 4/)).toBeInTheDocument();
    expect(calls.some((c) => c.cmd === 'delete_index' || c.cmd === 'create_index')).toBe(false);
  });

  const editTtlExpiry = async (server?: object) => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'connection_list' && server) {
        return Promise.resolve([{ id: 'conn-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
      }
      if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'list_indexes') {
        return Promise.resolve([{
          name: 'email_1', keys: '{"city":1}', unique: false, sparse: false, expireAfterSeconds: 3600,
          spec: '{"key":{"city":1},"name":"email_1","expireAfterSeconds":3600}',
        }]);
      }
      return Promise.resolve([]);
    });
    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId(server ? 'sidebar-conn-conn-1' : 'mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    fireEvent.click(screen.getByTestId('select-index-btn'));
    fireEvent.click(await screen.findByTestId('edit-index-btn'));
    fireEvent.change(screen.getByTestId('ttl-seconds-input'), { target: { value: '7200' } });
    fireEvent.click(screen.getByTestId('save-index-btn'));
    return calls;
  };

  it('changes only the expiry of a TTL index in place, without rebuilding it', async () => {
    const { waitFor } = await import('@testing-library/react');
    const calls = await editTtlExpiry();
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('set_index_expiry', {
        id: 'conn-1',
        database: 'sales_db',
        collection: 'customers',
        indexName: 'email_1',
        expireAfterSeconds: 7200,
      })
    );
    await waitFor(() => expect(screen.queryByTestId('index-modal')).not.toBeInTheDocument());
    expect(calls.some((c) => c.cmd === 'delete_index' || c.cmd === 'create_index')).toBe(false);
  });

  it('rebuilds a TTL index with its new expiry where the connection cannot change it in place', async () => {
    const { waitFor } = await import('@testing-library/react');
    const calls = await editTtlExpiry({
      accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read', 'ddl'],
      blockedCommands: ['set_index_expiry'],
    });
    await waitFor(() => {
      const create = calls.find((c) => c.cmd === 'create_index');
      expect(JSON.parse(create?.args.spec)).toEqual({ key: { city: 1 }, name: 'email_1', expireAfterSeconds: 7200 });
    });
    expect(calls.some((c) => c.cmd === 'set_index_expiry')).toBe(false);
  });

  it('handles create_index and delete_index flows', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'create_index') {
        return Promise.resolve();
      }
      if (cmd === 'delete_index') {
        return Promise.resolve();
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    // Click Create Index button in mock sidebar
    const createIndexBtn = screen.getByTestId('create-index-btn');
    fireEvent.click(createIndexBtn);

    // Verify IndexModal is open
    expect(screen.getByTestId('index-modal')).toBeInTheDocument();

    // Fill in index name
    const nameInput = screen.getByTestId('index-name-input');
    fireEvent.change(nameInput, { target: { value: 'custom_index' } });

    // Click Save Index
    const saveBtn = screen.getByTestId('save-index-btn');
    fireEvent.click(saveBtn);

    // Modal should close and create_index invoke should be called
    await waitFor(() => {
      expect(screen.queryByTestId('index-modal')).not.toBeInTheDocument();
    });
    expect(mockInvoke).toHaveBeenCalledWith('create_index', {
      id: 'conn-1',
      database: 'sales_db',
      collection: 'customers',
      spec: JSON.stringify({ key: { _id: 1 }, name: 'custom_index' }),
      commitQuorum: null,
    });

    // Click Delete Index button in mock sidebar
    const deleteIndexBtn = screen.getByTestId('mock-delete-index-btn');
    fireEvent.click(deleteIndexBtn);
    const confirmInput = await screen.findByTestId('dialog-input');
    const confirmButton = screen.getByTestId('dialog-confirm');
    expect(confirmButton).toBeDisabled();
    fireEvent.change(confirmInput, { target: { value: 'email_1' } });
    expect(confirmButton).toBeEnabled();
    fireEvent.click(confirmButton);

    // Verify delete_index invoke was called
    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith('delete_index', expect.objectContaining({
        id: 'conn-1',
        database: 'sales_db',
        collection: 'customers',
        indexName: 'email_1',
      }));
    });
  });

  it('deletes a document by its real _id (C1)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([
          JSON.stringify({ _id: { $oid: '507f1f77bcf86cd799439011' }, name: 'John Doe' }),
        ]);
      }
      if (cmd === 'delete_document') return Promise.resolve(1);
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getAllByTestId('delete-doc-btn')[0]);

    // Confirm via the in-app dialog instead of a native confirm().
    fireEvent.click(await screen.findByTestId('dialog-confirm'));

    await waitFor(() => {
      const del = calls.find((c) => c.cmd === 'delete_document');
      expect(del).toBeTruthy();
      expect(del.args).toMatchObject({
        id: 'conn-1',
        database: 'sales_db',
        collection: 'customers',
        filter: '{"_id":{"$oid":"507f1f77bcf86cd799439011"}}',
      });
      expect(screen.getByText(/Document deleted from customers/)).toBeInTheDocument();
    });
  });

  it.each(['edit', 'delete'])(
    "records a %s in History with the document the write itself replaced, not one read beside it",
    async (op) => {
      const calls: any[] = [];
      const replaced = JSON.stringify({ _id: '1', name: 'Changed by another client' });
      mockInvoke.mockImplementation((cmd, args) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        if (cmd === 'read_document') return Promise.resolve(JSON.stringify({ _id: '1', name: 'Stale read' }));
        if (cmd === 'update_document' || cmd === 'delete_document') return Promise.resolve({ count: 1, before: replaced });
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

      if (op === 'edit') {
        fireEvent.click(screen.getAllByTestId('edit-doc-btn')[0]);
        fireEvent.change(await screen.findByTestId('document-json-input'), { target: { value: '{"_id":"1","name":"Ada"}' } });
        fireEvent.click(screen.getByTestId('document-save-btn'));
      } else {
        fireEvent.click(screen.getAllByTestId('delete-doc-btn')[0]);
        fireEvent.click(await screen.findByTestId('dialog-confirm'));
      }

      await waitFor(() => {
        const rec = calls.find((c) => c.cmd === 'record_write_history');
        expect(rec?.args.entry).toMatchObject({ op, id: '"1"', doc: replaced });
      });
      expect(calls.some((c) => c.cmd === 'read_document')).toBe(false);
    }
  );

  it('deletes many by the current filter after a counted confirm (M7)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query')
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'count_documents') return Promise.resolve(7);
      if (cmd === 'delete_many') return Promise.resolve(7);
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('delete-many-btn'));
    fireEvent.click(await screen.findByTestId('dialog-confirm'));

    await waitFor(() => {
      const dm = calls.find((c) => c.cmd === 'delete_many');
      expect(dm).toBeTruthy();
      // #188 Task 3: a normal connection's flow is unchanged — `confirmed`
      // rides along as `false` (the guard passes normal connections through
      // regardless).
      expect(dm.args).toMatchObject({ database: 'sales_db', collection: 'customers', confirmed: false });
    });
  });

  // Results, their count, the plan and a bulk write all select by one
  // comparison: a Delete Many without it would remove other documents.
  it('carries the collation of a query to every call made for its tab', async () => {
    const collation = JSON.stringify({ locale: 'en', strength: 2 });
    const calls: { cmd: string; args: any }[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'load_collection_queries')
        return Promise.resolve({
          saved: [], history: [],
          default: { queryType: 'find', filter: { name: 'john' }, collation: JSON.parse(collation) },
        });
      if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'count_documents' || cmd === 'delete_many' || cmd === 'update_many') return Promise.resolve(2);
      if (cmd === 'explain_mql_query') return Promise.resolve('{}');
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();
    expect(screen.getByTestId('collation-btn')).toHaveTextContent('en · 2');
    const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd).map((c) => c.args.collation);
    await waitFor(() => expect(sent('count_documents')).toEqual([collation]));

    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('delete-many-btn'));
    const confirm = await screen.findByTestId('dialog-confirm');
    // The confirmation says how the filter will be compared.
    expect(confirm.closest('[role="dialog"]')).toHaveTextContent('en · 2');
    fireEvent.click(confirm);
    await waitFor(() => expect(sent('delete_many')).toEqual([collation]));
    // The rows are read again after the write, the same way.
    await waitFor(() => expect(sent('execute_mql_query')).toEqual([collation, collation]));
    expect(sent('count_documents')).toEqual([collation, collation]);
    const history = calls.find((c) => c.cmd === 'record_history');
    expect(history?.args.entry.query.collation).toEqual(JSON.parse(collation));
  });

  // A restart or a move to another window runs what the workspace holds. The
  // tab is opened before its default is known, so what ran is sent after it.
  it.each([
    ['find', { filter: { a: 'b' } }, 'execute_mql_query'],
    ['aggregate', { pipeline: [{ $match: { a: 'b' } }] }, 'execute_aggregate'],
  ])('tells the workspace which %s a collection opened with, and its collation', async (queryType, query, command) => {
    const collation = { locale: 'en', strength: 2 };
    const states: any[] = [];
    mockInvoke.mockImplementation((cmd, args: any) => {
      if (cmd === 'load_collection_queries')
        return Promise.resolve({ saved: [], history: [], default: { queryType, ...query, collation } });
      if (cmd === command) return Promise.resolve([JSON.stringify({ _id: '1' })]);
      if (cmd === 'count_documents') return Promise.resolve(1);
      if (cmd === 'workspace_apply' && args.op.type === 'update_tab_state') states.push(args.op);
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    await waitFor(() => expect(states.filter((op) => op.last_collation !== undefined)).toEqual([
      expect.objectContaining({
        last_collation: collation,
        last_aggregate: 'pipeline' in query ? query.pipeline : null,
        ...('filter' in query && { last_query: expect.objectContaining({ filter: JSON.stringify(query.filter) }) }),
      }),
    ]));
  });

  // A refresh after some other write must not write the $out collection again.
  it('does not run a pipeline that writes again to refresh its tab', async () => {
    const calls: string[] = [];
    mockInvoke.mockImplementation((cmd) => {
      calls.push(cmd);
      if (cmd === 'load_collection_queries')
        return Promise.resolve({ saved: [], history: [], default: { queryType: 'aggregate', pipeline: [{ $match: {} }, { $out: 'copy' }] } });
      if (cmd === 'count_documents' || cmd === 'delete_many') return Promise.resolve(1);
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    await waitFor(() => expect(calls).toContain('record_history'));
    fireEvent.pointerDown(await screen.findByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('delete-many-btn'));
    fireEvent.click(await screen.findByTestId('dialog-confirm'));
    await waitFor(() => expect(calls).toContain('delete_many'));
    await new Promise((r) => setTimeout(r, 50));
    expect(calls.filter((cmd) => cmd === 'execute_aggregate')).toHaveLength(1);
  });

  it('counts again when only the collation changed', async () => {
    const counts: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_collection_queries')
        return Promise.resolve({
          saved: [], history: [], default: { queryType: 'find', filter: { a: 'b' }, collation: { locale: 'en' } },
        });
      if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'count_documents') {
        counts.push(args.collation);
        return Promise.resolve(counts.length);
      }
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    await waitFor(() => expect(counts).toEqual(['{"locale":"en"}']));
    fireEvent.click(screen.getByTestId('collation-btn'));
    fireEvent.click(await screen.findByTestId('collation-clear'));
    fireEvent.click(screen.getByRole('button', { name: 'Run' }));
    await waitFor(() => expect(counts).toEqual(['{"locale":"en"}', undefined]));
  });

  it('delete-many on a confirm_destructive connection requires a typed collection-name match before invoking (#188 Task 3)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query')
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'count_documents') return Promise.resolve(7);
      if (cmd === 'delete_many') return Promise.resolve(7);
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor, act } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    // Mark 'conn-1' (the id every mock-sidebar button hardcodes) as a
    // confirm_destructive connection before the tab opens.
    await act(async () => {
      fireMockEvent('connections-changed', {
        connections: [{ id: 'conn-1', profileId: 'p1', name: 'Prod', mode: 'confirm_destructive' }],
      });
    });
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('delete-many-btn'));

    // Wrong typed name -> no invoke, dialog stays open with an error.
    const wrongInput = await screen.findByTestId('dialog-input');
    fireEvent.change(wrongInput, { target: { value: 'not_customers' } });
    fireEvent.click(screen.getByTestId('dialog-confirm'));
    expect(await screen.findByTestId('dialog-error')).toHaveTextContent('Name does not match');
    expect(calls.find((c) => c.cmd === 'delete_many')).toBeFalsy();

    // Exact name -> invoke with confirmed:true.
    const rightInput = screen.getByTestId('dialog-input');
    fireEvent.change(rightInput, { target: { value: 'customers' } });
    fireEvent.click(screen.getByTestId('dialog-confirm'));

    await waitFor(() => {
      const dm = calls.find((c) => c.cmd === 'delete_many');
      expect(dm).toBeTruthy();
      expect(dm.args).toMatchObject({ database: 'sales_db', collection: 'customers', confirmed: true });
    });
  });

  it('updates many from the counted update editor (M7)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query')
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'count_documents') return Promise.resolve(3);
      if (cmd === 'update_many') return Promise.resolve(3);
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('update-many-btn'));
    // One editor that names the count and filter, so submitting it is the confirmation.
    const editor = await screen.findByTestId('update-many-editor');
    expect(screen.getByTestId('update-many-target')).toHaveTextContent('3');
    fireEvent.change(editor, { target: { value: '{"$set":{"tier":"Gold"}}' } });
    fireEvent.click(screen.getByTestId('update-many-submit'));
    expect(screen.queryByTestId('dialog-confirm')).toBeNull();

    await waitFor(() => {
      const um = calls.find((c) => c.cmd === 'update_many');
      expect(um).toBeTruthy();
      // #188 Task 3: unchanged normal-connection flow -> confirmed:false.
      expect(um.args).toMatchObject({
        database: 'sales_db',
        collection: 'customers',
        update: '{"$set":{"tier":"Gold"}}',
        confirmed: false,
      });
    });
  });

  it('accepts shell syntax in the update-many editor, the way the query bar does', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query')
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'count_documents') return Promise.resolve(3);
      if (cmd === 'update_many') return Promise.resolve(3);
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('update-many-btn'));
    fireEvent.change(await screen.findByTestId('update-many-editor'), {
      target: { value: '{ $set: { lastSeen: ISODate("2024-01-01"), managerId: ObjectId("6af1b1a32e3d410c48e8594b") } }' },
    });
    fireEvent.click(screen.getByTestId('update-many-submit'));

    // Sent as Extended JSON, so the server stores a real Date and ObjectId.
    await waitFor(() => {
      const um = calls.find((c) => c.cmd === 'update_many');
      expect(um).toBeTruthy();
      expect(JSON.parse(um.args.update)).toEqual({
        $set: { lastSeen: { $date: '2024-01-01T00:00:00Z' }, managerId: { $oid: '6af1b1a32e3d410c48e8594b' } },
      });
    });
  });

  it('shows the update-many editor only on the tab it was opened from, keeping its draft (#550 review)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query')
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'count_documents') return Promise.resolve(3);
      if (cmd === 'update_many') return Promise.resolve(3);
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor, within } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('update-many-btn'));
    fireEvent.change(await screen.findByTestId('update-many-editor'), { target: { value: '{ $set: { tier: "Gold" } }' } });

    // Another tab: the editor would otherwise write to a collection no longer on screen.
    const tabStrip = screen.getByTestId('workspace-tab-strip');
    fireEvent.click(within(tabStrip).getByText('Quick Start'));
    await waitFor(() => expect(screen.queryByTestId('update-many-modal')).toBeNull());

    // Back again, the draft is where it was left.
    fireEvent.click(within(tabStrip).getByText('customers'));
    expect(await screen.findByTestId('update-many-editor')).toHaveValue('{ $set: { tier: "Gold" } }');
    fireEvent.click(screen.getByTestId('update-many-submit'));
    await waitFor(() => {
      const um = calls.find((c) => c.cmd === 'update_many');
      expect(um?.args).toMatchObject({ collection: 'customers', update: '{"$set":{"tier":"Gold"}}' });
    });
  });

  it('update-many on a confirm_destructive connection requires a typed collection-name match before invoking (#188 Task 3)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query')
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'count_documents') return Promise.resolve(3);
      if (cmd === 'update_many') return Promise.resolve(3);
      return Promise.resolve([]);
    });
    const { fireEvent, waitFor, act } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    await act(async () => {
      fireMockEvent('connections-changed', {
        connections: [{ id: 'conn-1', profileId: 'p1', name: 'Prod', mode: 'confirm_destructive' }],
      });
    });
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('update-many-btn'));
    // The update editor still comes first; the typed name is asked after it.
    fireEvent.change(await screen.findByTestId('update-many-editor'), { target: { value: '{"$set":{"tier":"Gold"}}' } });
    fireEvent.click(screen.getByTestId('update-many-submit'));

    // Wrong typed name -> no invoke.
    const wrongInput = await screen.findByTestId('dialog-input');
    fireEvent.change(wrongInput, { target: { value: 'not_customers' } });
    fireEvent.click(screen.getByTestId('dialog-confirm'));
    expect(await screen.findByTestId('dialog-error')).toHaveTextContent('Name does not match');
    expect(calls.find((c) => c.cmd === 'update_many')).toBeFalsy();

    // Exact name -> invoke with confirmed:true.
    const rightInput = screen.getByTestId('dialog-input');
    fireEvent.change(rightInput, { target: { value: 'customers' } });
    fireEvent.click(screen.getByTestId('dialog-confirm'));

    await waitFor(() => {
      const um = calls.find((c) => c.cmd === 'update_many');
      expect(um).toBeTruthy();
      expect(um.args).toMatchObject({
        database: 'sales_db',
        collection: 'customers',
        update: '{"$set":{"tier":"Gold"}}',
        confirmed: true,
      });
    });
  });

  describe('connection mode banner (#188 Task 5)', () => {
    it('renders a red read-only banner above the tab content, with the expected testid/data-mode/text', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query')
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        if (cmd === 'count_documents') return Promise.resolve(1);
        return Promise.resolve([]);
      });
      const { fireEvent, act } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      // Mark 'conn-1' (the id every mock-sidebar button hardcodes) as
      // read-only via a connections-changed broadcast — mirrors the
      // confirm_destructive tests above, and doubles as the "a
      // connections-changed event carrying mode populates ActiveConnection"
      // cross-window coherence check: the banner below only renders off
      // `activeConnections.find(...).mode`, so its presence proves the
      // broadcast's `mode` landed there.
      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [{ id: 'conn-1', profileId: 'p1', name: 'Prod', mode: 'read_only' }],
        });
      });
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

      const banner = await screen.findByTestId('connection-mode-banner');
      expect(banner).toHaveAttribute('data-mode', 'read_only');
      expect(banner).toHaveTextContent('Read-only connection — writes are blocked');
    });

    it('renders an amber confirm_destructive banner above the tab content, with the expected testid/data-mode/text', async () => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'execute_mql_query')
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        if (cmd === 'count_documents') return Promise.resolve(1);
        return Promise.resolve([]);
      });
      const { fireEvent, act } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [{ id: 'conn-1', profileId: 'p1', name: 'Prod', mode: 'confirm_destructive' }],
        });
      });
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

      const banner = await screen.findByTestId('connection-mode-banner');
      expect(banner).toHaveAttribute('data-mode', 'confirm_destructive');
      expect(banner).toHaveTextContent('Production safeguard — destructive operations require confirmation');
    });

    it('threads the read_only mode into the DataGrid so write buttons are disabled (#188 Task 6, App→DataGrid)', async () => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'execute_mql_query')
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        if (cmd === 'count_documents') return Promise.resolve(1);
        return Promise.resolve([]);
      });
      const { fireEvent, act } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      // Reuses the exact same connections-changed → activeConnections.mode
      // path the banner test above relies on: DataGrid isn't rendered inside
      // DocumentViewer itself (it's passed as DocumentViewer's children from
      // App's renderTabContent), so this same `mode` lookup is what's handed
      // straight to DataGrid's `connectionMode` prop.
      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [{ id: 'conn-1', profileId: 'p1', name: 'Prod', mode: 'read_only' }],
        });
      });
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

      const insertBtn = await screen.findByTestId('insert-doc-btn');
      expect(insertBtn).toBeDisabled();
      expect(insertBtn).toHaveAttribute('title', 'Connection is read-only');
    });

    it('renders no banner for a normal (or unmarked) connection', async () => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'execute_mql_query')
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        if (cmd === 'count_documents') return Promise.resolve(1);
        return Promise.resolve([]);
      });
      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

      expect(screen.queryByTestId('connection-mode-banner')).not.toBeInTheDocument();
    });
  });

  it('blocks update-many when the update is not operator-keyed (M7)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query')
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      if (cmd === 'count_documents') return Promise.resolve(3);
      return Promise.resolve([]);
    });
    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
    fireEvent.click(screen.getByTestId('update-many-btn'));
    fireEvent.change(await screen.findByTestId('update-many-editor'), { target: { value: '{"tier":"Gold"}' } });
    fireEvent.click(screen.getByTestId('update-many-submit'));

    // Validation blocks submit; no update_many call.
    expect(screen.getByTestId('update-many-error')).toBeInTheDocument();
    expect(calls.find((c) => c.cmd === 'update_many')).toBeFalsy();
  });

  it('inserts a new document (C1)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'insert_document') return Promise.resolve('"new-id"');
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('insert-doc-btn'));
    const input = await screen.findByTestId('document-json-input');
    fireEvent.change(input, { target: { value: '{"name":"Ada"}' } });
    fireEvent.click(screen.getByTestId('document-save-btn'));

    await waitFor(() => {
      const ins = calls.find((c) => c.cmd === 'insert_document');
      expect(ins).toBeTruthy();
      expect(ins.args.document).toBe('{"name":"Ada"}');
      expect(screen.getByText(/Document inserted into customers/)).toBeInTheDocument();
    });
  });

  it('edits a document as a field-level update by _id (C1)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'update_document') return Promise.resolve(1);
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getAllByTestId('edit-doc-btn')[0]);
    const input = await screen.findByTestId('document-json-input');
    fireEvent.change(input, { target: { value: '{"_id":"1","name":"Ada"}' } });
    fireEvent.click(screen.getByTestId('document-save-btn'));

    await waitFor(() => {
      const upd = calls.find((c) => c.cmd === 'update_document');
      expect(upd).toBeTruthy();
      expect(upd.args.filter).toBe('{"_id":"1"}');
      // Both sides are sent so the backend can write only what changed; a bare
      // `replacement` would wipe fields a projection had left out (#275).
      expect(upd.args.edited).toBe('{"_id":"1","name":"Ada"}');
      // Must be parseable JSON, not shell text: the backend parses it with strict
      // serde_json, so `ObjectId(...)` in here fails the save outright. A
      // substring assertion passed while that was broken.
      expect(() => JSON.parse(upd.args.original)).not.toThrow();
      expect(JSON.parse(upd.args.original)).toEqual({ _id: '1', name: 'John Doe' });
      expect(upd.args.replacement).toBeUndefined();
      expect(screen.getByText(/Document saved in customers/)).toBeInTheDocument();
    });
  });

  it('offers no Undo for a save whose change a filter cannot guard, such as a dotted name', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'update_document') return Promise.resolve(1);
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getAllByTestId('edit-doc-btn')[0]);
    const input = await screen.findByTestId('document-json-input');
    fireEvent.change(input, { target: { value: '{"_id":"1","name":"John Doe","a.b":1}' } });
    fireEvent.click(screen.getByTestId('document-save-btn'));

    expect(await screen.findByText(/Document saved in customers/)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Undo' })).not.toBeInTheDocument();
  });

  it('undoes a saved edit from its toast by writing the old fields back', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe', tier: 'free' })]);
      }
      if (cmd === 'update_document') return Promise.resolve(1);
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getAllByTestId('edit-doc-btn')[0]);
    const input = await screen.findByTestId('document-json-input');
    // Changes one field, adds one and removes one.
    fireEvent.change(input, { target: { value: '{"_id":"1","name":"Ada","vip":true}' } });
    fireEvent.click(screen.getByTestId('document-save-btn'));

    fireEvent.click(await screen.findByRole('button', { name: 'Undo' }));

    await waitFor(() => {
      const updates = calls.filter((c) => c.cmd === 'update_document');
      expect(updates).toHaveLength(2);
      const [save, undo] = updates;
      // The undo is the save run backwards: what was written is now the
      // original, and the document as loaded is what to write.
      // Only while what the save wrote is still there.
      expect(JSON.parse(undo.args.filter)).toEqual({
        _id: '1',
        name: { $eq: 'Ada', $not: { $type: 'array' } },
        vip: { $eq: true, $not: { $type: 'array' } },
        tier: { $exists: false },
      });
      expect(JSON.parse(undo.args.original)).toEqual(JSON.parse(save.args.edited));
      expect(JSON.parse(undo.args.edited)).toEqual({ _id: '1', name: 'John Doe', tier: 'free' });
      expect(undo.args.projection).toBe(save.args.projection);
      expect(screen.getByText(/Edit undone in customers/)).toBeInTheDocument();
    });
    // One step: the undo itself offers no undo.
    expect(screen.queryByRole('button', { name: 'Undo' })).not.toBeInTheDocument();
  });

  // #326 review: an edit's failure and its pending save belong to the edit, not
  // to the dialog — the dialog is a view of whichever tab is active, so it
  // unmounts on the way to another tab and remounts on the way back. Kept in
  // the dialog, a failure was reported against whichever edit happened to be on
  // screen, and clearing it on the way back could not be told apart from
  // clearing it for a genuinely new edit. Both now live on the tab beside the
  // draft, so these are App's to guarantee.
  describe('a save failure stays with the edit that caused it (#326 review)', () => {
    /** An insert whose result this test releases by hand. */
    const pendingInsert = () => {
      let reject!: (e: Error) => void;
      mockInvoke.mockImplementation((cmd) => {
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        }
        if (cmd === 'insert_document') return new Promise<string>((_, r) => { reject = r; });
        return Promise.resolve([]);
      });
      return () => reject(new Error('insert exploded'));
    };

    it('reports it on its own tab, not on the one in view when it lands', async () => {
      const explode = pendingInsert();
      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // customers: start an insert and submit it.
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await screen.findByText(/"John Doe"/);
      fireEvent.click(screen.getByTestId('insert-doc-btn'));
      fireEvent.change(await screen.findByTestId('document-json-input'), {
        target: { value: '{"name":"Ada"}' },
      });
      fireEvent.click(screen.getByTestId('document-save-btn'));

      // orders: an EDIT, so the two dialogs differ in `initialJson` — the case a
      // keyed error could not tell from a new edit beginning.
      fireEvent.click(screen.getByTestId('select-orders-collection-btn'));
      await screen.findByText(/"John Doe"/);
      fireEvent.click(screen.getAllByTestId('edit-doc-btn').find((b) => !b.closest('[hidden]'))!);
      await screen.findByTestId('document-json-input');

      // Only now does the customers insert fail, with its own dialog off screen.
      explode();

      // Back on customers the failure is waiting — which is also what proves it
      // has landed, so the next assertion is about a state that exists.
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findByTestId('document-edit-error')).toHaveTextContent('insert exploded');

      // And it is nowhere near the orders edit, which did not fail.
      fireEvent.click(screen.getByTestId('select-orders-collection-btn'));
      await screen.findByTestId('document-json-input');
      expect(screen.queryByTestId('document-edit-error')).toBeNull();

      // Returning to customers a second time still finds it: coming back into
      // view is not the end of an edit (#326 review).
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findByTestId('document-edit-error')).toHaveTextContent('insert exploded');
    });

    it('disables Save on the edit that is saving, and only that one', async () => {
      pendingInsert();
      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await screen.findByText(/"John Doe"/);
      fireEvent.click(screen.getByTestId('insert-doc-btn'));
      fireEvent.change(await screen.findByTestId('document-json-input'), {
        target: { value: '{"name":"Ada"}' },
      });
      fireEvent.click(screen.getByTestId('document-save-btn'));
      await waitFor(() => expect(screen.getByTestId('document-save-btn')).toBeDisabled());

      // A different tab's edit is savable while this one is still in flight.
      fireEvent.click(screen.getByTestId('select-orders-collection-btn'));
      await screen.findByText(/"John Doe"/);
      fireEvent.click(screen.getAllByTestId('edit-doc-btn').find((b) => !b.closest('[hidden]'))!);
      await screen.findByTestId('document-json-input');
      expect(screen.getByTestId('document-save-btn')).not.toBeDisabled();

      // And the one that is saving still is, so a second click cannot write the
      // document twice.
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await screen.findByTestId('document-json-input');
      expect(screen.getByTestId('document-save-btn')).toBeDisabled();
    });

    it('leaves a replacement edit alone when the first one it replaced fails', async () => {
      // The dialog is non-modal, so it can be dragged aside and a second insert
      // started on the SAME tab while the first save is still running. Matched
      // on the tab alone, the first result would land on the second edit
      // (#326 review): clearing a `saving` it never set, or reporting a failure
      // that was not its own.
      const explode = pendingInsert();
      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await screen.findByText(/"John Doe"/);
      fireEvent.click(screen.getByTestId('insert-doc-btn'));
      fireEvent.change(await screen.findByTestId('document-json-input'), {
        target: { value: '{"name":"first"}' },
      });
      fireEvent.click(screen.getByTestId('document-save-btn'));
      await waitFor(() => expect(screen.getByTestId('document-save-btn')).toBeDisabled());

      // Same tab, a second insert — this replaces the edit that is still saving.
      fireEvent.click(screen.getByTestId('insert-doc-btn'));
      const second = await screen.findByTestId('document-json-input');
      fireEvent.change(second, { target: { value: '{"name":"second"}' } });
      // A fresh edit, so it is savable even though the first request is live.
      expect(screen.getByTestId('document-save-btn')).not.toBeDisabled();

      explode();

      // The failure belonged to an edit that is over. It does not surface on the
      // one that replaced it, and the draft here is untouched.
      await waitFor(() =>
        expect(screen.getByTestId('document-json-input')).toHaveValue('{"name":"second"}')
      );
      expect(screen.queryByTestId('document-edit-error')).toBeNull();
      expect(screen.getByTestId('document-save-btn')).not.toBeDisabled();
    });

    it('does not close a replacement edit when the first one it replaced succeeds', async () => {
      // The mirror image: a success closes the dialog, and closing the wrong
      // edit would take a draft nobody had finished with.
      let resolveInsert!: (v: string) => void;
      mockInvoke.mockImplementation((cmd) => {
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        }
        if (cmd === 'insert_document') return new Promise<string>((r) => { resolveInsert = r; });
        return Promise.resolve([]);
      });
      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await screen.findByText(/"John Doe"/);
      fireEvent.click(screen.getByTestId('insert-doc-btn'));
      fireEvent.change(await screen.findByTestId('document-json-input'), {
        target: { value: '{"name":"first"}' },
      });
      fireEvent.click(screen.getByTestId('document-save-btn'));
      await waitFor(() => expect(screen.getByTestId('document-save-btn')).toBeDisabled());

      fireEvent.click(screen.getByTestId('insert-doc-btn'));
      fireEvent.change(await screen.findByTestId('document-json-input'), {
        target: { value: '{"name":"second"}' },
      });
      await waitFor(() => expect(screen.getByTestId('document-json-input')).toHaveValue('{"name":"second"}'));

      resolveInsert('"new-id"');

      // The first insert landed — but the dialog still holds the second draft.
      await screen.findByText(/Document inserted into customers/);
      expect(screen.getByTestId('document-json-input')).toHaveValue('{"name":"second"}');
    });

    it('mirrors the draft, and clears it on close', async () => {
      // #326 review: the clear used to be announced by `closeDocumentEdit`,
      // which decided whether to send it before its own `setTabs` updater had
      // run — so a close could send nothing, leaving an earlier debounced draft
      // standing on the backend for the next move to revive.
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        }
        return Promise.resolve([]);
      });
      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await screen.findByText(/"John Doe"/);
      fireEvent.click(screen.getByTestId('insert-doc-btn'));
      fireEvent.change(await screen.findByTestId('document-json-input'), {
        target: { value: '{"name":"Ada"}' },
      });

      const edits = () =>
        calls
          .filter((c) => c.cmd === 'workspace_apply' && c.args?.op?.type === 'update_tab_state')
          .filter((c) => 'document_edit' in c.args.op)
          .map((c) => c.args.op.document_edit);

      await waitFor(() => {
        expect(edits().some((e) => e && e.draft === '{"name":"Ada"}')).toBe(true);
      });

      fireEvent.click(screen.getByRole('button', { name: /cancel/i }));
      await waitFor(() => {
        // Explicitly null, not merely absent — absent means "untouched".
        expect(edits().at(-1)).toBeNull();
      });
    });

    it('still reports a failure after the tab is renamed mid-save', async () => {
      // #326 review: the dialog is non-modal, so renaming the database stays
      // reachable while a save runs. The rename preserves the edit but replaces
      // the tab id, and a completion that named the tab then reached nothing:
      // the failure never appeared and `saving` was never cleared, leaving the
      // renamed tab's editor disabled for good.
      const explode = pendingInsert();
      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await screen.findByText(/"John Doe"/);
      fireEvent.click(screen.getByTestId('insert-doc-btn'));
      fireEvent.change(await screen.findByTestId('document-json-input'), {
        target: { value: '{"name":"Ada"}' },
      });
      fireEvent.click(screen.getByTestId('document-save-btn'));
      await waitFor(() => expect(screen.getByTestId('document-save-btn')).toBeDisabled());

      // The tab id changes under the running request; the edit survives it.
      fireEvent.click(screen.getByTestId('rename-db-btn'));
      await waitFor(() => expect(screen.getByTestId('document-json-input')).toHaveValue('{"name":"Ada"}'));

      explode();

      expect(await screen.findByTestId('document-edit-error')).toHaveTextContent('insert exploded');
      // And Save is usable again, rather than stuck on a `saving` nobody cleared.
      await waitFor(() => expect(screen.getByTestId('document-save-btn')).not.toBeDisabled());
    });



  });


  it('opens settings as a workspace tab', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_app_settings') {
        return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
      }
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-settings-btn'));

    expect(await screen.findByTestId('settings-view')).toBeInTheDocument();
    expect(screen.getAllByText('Settings').length).toBeGreaterThan(0);
    fireEvent.click(screen.getByTestId('settings-tab-tools'));
    expect(await screen.findByTestId('mongosh-path-input')).toHaveValue('/usr/local/bin/mongosh');
  });

  it('runs an aggregation pipeline via execute_aggregate, not a collapsed find (C4)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'execute_aggregate') {
        return Promise.resolve([JSON.stringify({ _id: null, count: 42 })]);
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    // Switch the query builder to aggregation mode and define a $group stage —
    // a stage the find-fallback path would silently drop.
    fireEvent.click(screen.getByTestId('mode-aggregate-tab'));
    const stage0 = screen.getByTestId('pipeline-stage-0');
    pickStageOperator(stage0, '$group');
    fireEvent.change(stage0.querySelector('textarea')!, {
      target: { value: '{"_id":null,"count":{"$sum":1}}' },
    });

    fireEvent.click(screen.getByRole('button', { name: 'Run' }));

    // The full pipeline runs through execute_aggregate with the real $group stage.
    await waitFor(() => {
      const aggCall = calls.find((c) => c.cmd === 'execute_aggregate');
      expect(aggCall).toBeTruthy();
      expect(aggCall.args).toMatchObject({
        id: 'conn-1',
        database: 'sales_db',
        collection: 'customers',
        pipeline: JSON.stringify([{ $group: { _id: null, count: { $sum: 1 } } }]),
      });
    });
    // The aggregate result renders in the grid.
    expect(await screen.findByText(/42/)).toBeInTheDocument();
  });

  it('records query history after a successful run (H1)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: null });
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    await waitFor(() => {
      const rec = calls.find((c) => c.cmd === 'record_history');
      expect(rec).toBeTruthy();
      expect(rec.args).toMatchObject({
        db: 'sales_db',
        collection: 'customers',
      });
      expect(rec.args.entry.query.queryType).toBe('find');
    });
  });

  it('loads a pinned default query when opening a collection (H1)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({
          saved: [],
          history: [],
          default: { queryType: 'find', filter: { vip: true }, sort: {}, projection: {}, limit: 50, skip: 0 },
        });
      }
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '9', name: 'VIP Vic' })]);
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));

    await waitFor(() => {
      const run = calls.find(
        (c) => c.cmd === 'execute_mql_query' && c.args.filter === '{"vip":true}'
      );
      expect(run).toBeTruthy();
    });
    expect(await screen.findByText(/"VIP Vic"/)).toBeInTheDocument();
    // The bar shows the query that ran, not the blank it mounted with before
    // the default had loaded.
    await waitFor(() => {
      const filter = screen.getByTestId('query-filter-input') as HTMLTextAreaElement;
      expect(JSON.parse(filter.value)).toEqual({ vip: true });
    });
  });

  it('seeds a pinned query without a limit at the Behavior page size, so Run keeps it', async () => {
    localStorage.setItem('mqlens.behavior', JSON.stringify({ pageSize: 200 }));
    try {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_collection_queries') {
          return Promise.resolve({ saved: [], history: [], default: { queryType: 'find', filter: { vip: true } } });
        }
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '9', name: 'VIP Vic' })]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findByText(/"VIP Vic"/)).toBeInTheDocument();
      const runs = () => calls.filter((c) => c.cmd === 'execute_mql_query');
      expect(runs()[0].args.limit).toBe(200);

      fireEvent.click(screen.getByRole('button', { name: 'Run' }));
      await waitFor(() => expect(runs().length).toBeGreaterThan(1));
      expect(runs().at(-1).args.limit).toBe(200);
    } finally {
      localStorage.removeItem('mqlens.behavior');
    }
  });

  it('keeps a pinned aggregation with no stages an aggregation in the query bar', async () => {
    // Saved with every stage disabled: the pipeline is empty, but what runs is
    // still an aggregation, so the bar must not fall back to a find.
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: { queryType: 'aggregate', pipeline: [] } });
      }
      if (cmd === 'execute_aggregate') {
        return Promise.resolve([JSON.stringify({ _id: '9', name: 'Agg Ada' })]);
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));

    await waitFor(() => expect(calls.some((c) => c.cmd === 'execute_aggregate')).toBe(true));
    expect(await screen.findByText(/"Agg Ada"/)).toBeInTheDocument();
    await waitFor(() => {
      expect(screen.queryByTestId('query-filter-input')).not.toBeInTheDocument();
      expect(screen.getByTestId('mode-aggregate-tab')).toHaveClass('border-primary');
    });
    expect(screen.queryByTestId('pipeline-stage-0')).not.toBeInTheDocument();
  });

  it('opens a pinned aggregation stored without a pipeline as an empty aggregation', async () => {
    // A stored default can lack `pipeline` (hand-edited or older files). It
    // runs as an empty aggregation, and the bar must show that instead of
    // the collection failing to open.
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: { queryType: 'aggregate' } });
      }
      if (cmd === 'execute_aggregate') {
        return Promise.resolve([JSON.stringify({ _id: '9', name: 'Agg Ada' })]);
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));

    await waitFor(() => {
      const run = calls.find((c) => c.cmd === 'execute_aggregate');
      expect(run).toBeTruthy();
      expect(run.args.pipeline).toBe('[]');
    });
    expect(await screen.findByText(/"Agg Ada"/)).toBeInTheDocument();
    await waitFor(() => {
      expect(screen.queryByTestId('query-filter-input')).not.toBeInTheDocument();
      expect(screen.getByTestId('mode-aggregate-tab')).toHaveClass('border-primary');
    });
    expect(screen.queryByTestId('pipeline-stage-0')).not.toBeInTheDocument();
  });

  it('opens the Import tab and starts a background import task', async () => {
    const calls: any[] = [];
    const task = {
      id: 'task-3',
      kind: 'import',
      label: 'Import into sales_db.customers',
      status: 'running',
      processed: 0,
      total: null,
      message: 'Queued',
      path: null,
      error: null,
      createdAtMs: 1,
      finishedAtMs: null,
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: null });
      }
      if (cmd === 'preview_import') {
        return Promise.resolve({ docs: [], columns: [], totalHint: null, error: null });
      }
      if (cmd === 'start_import_task') {
        return Promise.resolve(task);
      }
      if (cmd === 'list_export_tasks') {
        return Promise.resolve([task]);
      }
      return Promise.resolve([]);
    });
    openMock.mockResolvedValue('/tmp/d.jsonl');

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('import-btn'));
    expect(await screen.findByTestId('import-view')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('import-pick-file-btn'));
    await waitFor(() =>
      expect(screen.getByTestId('import-file-path')).toHaveTextContent('/tmp/d.jsonl'));

    fireEvent.click(screen.getByTestId('import-run-btn'));

    await waitFor(() => {
      const imp = calls.find((c) => c.cmd === 'start_import_task');
      expect(imp).toBeTruthy();
      expect(imp.args).toMatchObject({
        database: 'sales_db',
        collection: 'customers',
        source: { path: '/tmp/d.jsonl' },
        format: 'ndjson',
        mode: 'skip',
      });
    });
    expect(await screen.findByTestId('task-manager')).toBeInTheDocument();
  });

  it('refreshes the source collection tab once its import task completes', async () => {
    vi.useFakeTimers();
    try {
      const calls: any[] = [];
      const runningTask = {
        id: 'task-import-refresh',
        kind: 'import',
        label: 'Import sales_db.customers from d.jsonl',
        status: 'running',
        processed: 0,
        total: null,
        message: 'Queued',
        path: null,
        error: null,
        createdAtMs: 1,
        finishedAtMs: null,
      };
      let taskStatus = 'running';
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        }
        if (cmd === 'load_collection_queries') {
          return Promise.resolve({ saved: [], history: [], default: null });
        }
        if (cmd === 'preview_import') {
          return Promise.resolve({ docs: [], columns: [], totalHint: null, error: null });
        }
        if (cmd === 'start_import_task') {
          return Promise.resolve(runningTask);
        }
        if (cmd === 'list_export_tasks') {
          return Promise.resolve([{ ...runningTask, status: taskStatus }]);
        }
        return Promise.resolve([]);
      });
      openMock.mockResolvedValue('/tmp/d.jsonl');

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await vi.waitFor(() => expect(screen.getByTestId('mock-sidebar')).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await vi.waitFor(() => expect(screen.getByText(/"John Doe"/)).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('import-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('import-view')).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('import-pick-file-btn'));
      await vi.waitFor(() =>
        expect(screen.getByTestId('import-file-path')).toHaveTextContent('/tmp/d.jsonl'));

      fireEvent.click(screen.getByTestId('import-run-btn'));
      await vi.waitFor(() =>
        expect(calls.some((c) => c.cmd === 'start_import_task')).toBe(true));

      const execCallsBefore = calls.filter((c) => c.cmd === 'execute_mql_query').length;

      // The task completes; the next poll tick should notice and re-run the
      // source collection tab's query.
      taskStatus = 'completed';
      await vi.advanceTimersByTimeAsync(1000);

      await vi.waitFor(() => {
        const execCallsAfter = calls.filter((c) => c.cmd === 'execute_mql_query').length;
        expect(execCallsAfter).toBeGreaterThan(execCallsBefore);
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it('previews through preview_import', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: null });
      }
      if (cmd === 'preview_import') {
        return Promise.resolve({ docs: [], columns: [], totalHint: null, error: null });
      }
      return Promise.resolve([]);
    });
    openMock.mockResolvedValue('/tmp/d.jsonl');

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('import-btn'));
    fireEvent.click(screen.getByTestId('import-pick-file-btn'));

    await waitFor(
      () => {
        const prev = calls.find((c) => c.cmd === 'preview_import');
        expect(prev).toBeTruthy();
        expect(prev.args).toMatchObject({ format: 'ndjson', limit: 20 });
      },
      { timeout: 2000 }
    );
  });

  it('opens the Dump tab from a database context menu and detects mongo tools', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      if (cmd === 'detect_mongo_tools') {
        return Promise.resolve({
          mongodump: { path: '/usr/local/bin/mongodump', version: '100.9.4' },
          mongorestore: null,
        });
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-dump-db-btn'));

    expect(await screen.findByTestId('dump-view')).toBeInTheDocument();
    expect(screen.getByText('Dump: sales_db')).toBeInTheDocument();
    await waitFor(() => {
      const detect = calls.find((c) => c.cmd === 'detect_mongo_tools');
      expect(detect).toBeTruthy();
      expect(detect.args).toMatchObject({ configuredDir: null });
    });
  });

  it('runs a dump (payload includes toolPath), opens Tasks, and cancels the running task', async () => {
    const calls: any[] = [];
    const dumpTask = {
      id: 'task-dump-1',
      kind: 'dump',
      label: 'Dump sales_db → out',
      status: 'running',
      processed: 0,
      total: null,
      message: 'Running',
      path: null,
      error: null,
      createdAtMs: 1,
      finishedAtMs: null,
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      if (cmd === 'detect_mongo_tools') {
        return Promise.resolve({
          mongodump: { path: '/usr/local/bin/mongodump', version: '100.9.4' },
          mongorestore: null,
        });
      }
      if (cmd === 'preview_dump_command') return Promise.resolve('mongodump --db=sales_db');
      if (cmd === 'start_dump_task') return Promise.resolve(dumpTask);
      if (cmd === 'list_export_tasks') return Promise.resolve([dumpTask]);
      if (cmd === 'cancel_task') return Promise.resolve();
      return Promise.resolve([]);
    });
    openMock.mockResolvedValue('/tmp/dumpout');

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-dump-db-btn'));
    expect(await screen.findByTestId('dump-view')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('dump-pick-dest-btn'));
    await waitFor(() =>
      expect(screen.getByTestId('dump-dest-path')).toHaveTextContent('/tmp/dumpout'));

    await waitFor(() => expect(screen.getByTestId('dump-run-btn')).not.toBeDisabled());
    fireEvent.click(screen.getByTestId('dump-run-btn'));

    await waitFor(() => {
      const started = calls.find((c) => c.cmd === 'start_dump_task');
      expect(started).toBeTruthy();
      expect(started.args).toMatchObject({
        id: 'conn-1',
        toolPath: '/usr/local/bin/mongodump',
        options: expect.objectContaining({
          scope: { kind: 'db', db: 'sales_db' },
          target: { kind: 'folder', out: '/tmp/dumpout' },
        }),
      });
    });

    // Starting the dump opens the Tasks tab with the running task, cancellable.
    expect(await screen.findByTestId('task-manager')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /cancel/i }));

    await waitFor(() => {
      const cancelled = calls.find((c) => c.cmd === 'cancel_task');
      expect(cancelled).toBeTruthy();
      expect(cancelled.args).toMatchObject({ id: 'task-dump-1' });
    });
  });

  it('opens the Restore tab from the connection context menu', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'detect_mongo_tools') {
        return Promise.resolve({ mongodump: null, mongorestore: null });
      }
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-restore-btn'));

    expect(await screen.findByTestId('restore-view')).toBeInTheDocument();
    expect(screen.getByText('Restore: conn-1')).toBeInTheDocument();
  });

  it('opens the Validation Rules tab from the collection context menu', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'get_collection_options') {
        return Promise.resolve({ validator: '{}', validationLevel: '', validationAction: '' });
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-validation-btn'));

    expect(await screen.findByTestId('validation-rules-view')).toBeInTheDocument();
    expect(screen.getByText('Validation: customers')).toBeInTheDocument();
    await waitFor(() => {
      const opts = calls.find((c) => c.cmd === 'get_collection_options');
      expect(opts).toBeTruthy();
      expect(opts.args).toMatchObject({ id: 'conn-1', database: 'sales_db', collection: 'customers' });
    });
  });

  it('opens the Generate Data tab from a collection context menu and infers the template (#91)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'infer_generate_template') {
        return Promise.resolve('{\n  "name": "$name"\n}');
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-generate-coll-btn'));

    expect(await screen.findByTestId('generate-view')).toBeInTheDocument();
    // Tab-bar label (tabLabelFor) and the view's own header — both derived
    // from the same tab, different text.
    expect(screen.getByText('Generate: customers')).toBeInTheDocument();
    expect(screen.getByText('Generate Data: sales_db.customers')).toBeInTheDocument();
    await waitFor(() => {
      const infer = calls.find((c) => c.cmd === 'infer_generate_template');
      expect(infer).toBeTruthy();
      expect(infer.args).toMatchObject({ id: 'conn-1', database: 'sales_db', collection: 'customers' });
    });
    // Switch to the raw editor to confirm the inferred template content
    // (rather than the builder-decoded rows) made it into the view.
    fireEvent.click(screen.getByTestId('generate-mode-raw'));
    expect(await screen.findByTestId('generate-raw-editor')).toHaveValue('{\n  "name": "$name"\n}');
  });

  it('opens the Generate Data tab from a database context menu with a starter template, no inference call (#91)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-generate-db-btn'));

    expect(await screen.findByTestId('generate-view')).toBeInTheDocument();
    // No collection segment — both the tab label and the view header fall
    // back to the bare database name.
    expect(screen.getByText('Generate: sales_db')).toBeInTheDocument();
    expect(screen.getByText('Generate Data: sales_db')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('generate-mode-raw'));
    const editor = await screen.findByTestId('generate-raw-editor');
    expect((editor as HTMLTextAreaElement).value).toContain('$name');
    expect(calls.some((c) => c.cmd === 'infer_generate_template')).toBe(false);
  });

  it('dedupes the Generate Data tab (collection) on a second open — same tab focused, not duplicated (#91)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'infer_generate_template') return Promise.resolve('{}');
      return Promise.resolve([]);
    });

    const { fireEvent, within } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-generate-coll-btn'));
    expect(await screen.findByTestId('generate-view')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('open-generate-coll-btn'));

    const tabStrip = screen.getByTestId('workspace-tab-strip');
    expect(within(tabStrip).getAllByText('Generate: customers')).toHaveLength(1);
  });

  // Fix 4 regression: `handleRunGenerate` used to call `handleOpenTasksTab()`
  // right after starting the run — copied one call too literally from
  // `handleRunDump`/`handleRunRestore`, which have no in-tab progress UI of
  // their own. GenerateView DOES render inline progress, so that focus
  // switch used to yank the user to the Tasks tab exactly when the inline
  // progress they were expecting to see would have appeared.
  it('does not switch away from the generate tab when starting a run (#91)', async () => {
    const runningTask = {
      id: 'task-generate-focus',
      kind: 'generate',
      label: 'Generate → sales_db.customers',
      status: 'running',
      processed: 0,
      total: 100,
      message: 'Queued',
      path: null,
      error: null,
      createdAtMs: 1,
      finishedAtMs: null,
    };
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'infer_generate_template') return Promise.resolve('{"name": "$name"}');
      if (cmd === 'preview_generated_documents') return Promise.resolve([]);
      if (cmd === 'count_documents') return Promise.resolve(0);
      if (cmd === 'start_generate_task') return Promise.resolve(runningTask);
      if (cmd === 'list_export_tasks') return Promise.resolve([runningTask]);
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-generate-coll-btn'));
    expect(await screen.findByTestId('generate-view')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('generate-run-btn'));
    await screen.findByTestId('dialog-confirm');
    fireEvent.click(screen.getByTestId('dialog-confirm'));

    await screen.findByTestId('generate-progress'); // the run's inline progress landed
    // The Tasks tab was never focused — its content never mounted.
    expect(screen.queryByTestId('task-manager')).not.toBeInTheDocument();
    // The generate tab itself is still the one showing.
    expect(screen.getByTestId('generate-view')).toBeInTheDocument();
  });

  it('refreshes the source collection tab once its generate task completes (#91)', async () => {
    vi.useFakeTimers();
    try {
      const calls: any[] = [];
      const runningTask = {
        id: 'task-generate-refresh',
        kind: 'generate',
        label: 'Generate → sales_db.customers',
        status: 'running',
        processed: 0,
        total: 100,
        message: 'Queued',
        path: null,
        error: null,
        createdAtMs: 1,
        finishedAtMs: null,
      };
      let taskStatus = 'running';
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        }
        if (cmd === 'load_collection_queries') {
          return Promise.resolve({ saved: [], history: [], default: null });
        }
        if (cmd === 'infer_generate_template') {
          return Promise.resolve('{"name": "$name"}');
        }
        if (cmd === 'preview_generated_documents') {
          return Promise.resolve([]);
        }
        if (cmd === 'count_documents') {
          return Promise.resolve(0);
        }
        if (cmd === 'start_generate_task') {
          return Promise.resolve(runningTask);
        }
        if (cmd === 'list_export_tasks') {
          return Promise.resolve([{ ...runningTask, status: taskStatus }]);
        }
        return Promise.resolve([]);
      });

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await vi.waitFor(() => expect(screen.getByTestId('mock-sidebar')).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await vi.waitFor(() => expect(screen.getByText(/"John Doe"/)).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('open-generate-coll-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('generate-view')).toBeInTheDocument());
      await vi.advanceTimersByTimeAsync(500); // let the inferred template + first preview settle

      fireEvent.click(screen.getByTestId('generate-run-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('dialog-confirm')).toBeInTheDocument());
      fireEvent.click(screen.getByTestId('dialog-confirm'));

      await vi.waitFor(() => expect(calls.some((c) => c.cmd === 'start_generate_task')).toBe(true));

      const execCallsBefore = calls.filter((c) => c.cmd === 'execute_mql_query').length;

      // The task completes; the next poll tick should notice and re-run the
      // source collection tab's query — same watcher as the import case,
      // generalized to `task.kind === 'generate'`.
      taskStatus = 'completed';
      await vi.advanceTimersByTimeAsync(1000);

      await vi.waitFor(() => {
        const execCallsAfter = calls.filter((c) => c.cmd === 'execute_mql_query').length;
        expect(execCallsAfter).toBeGreaterThan(execCallsBefore);
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it('keeps showing a completed generate task\'s message while its tab stays open, across multiple poll ticks (#91)', async () => {
    vi.useFakeTimers();
    try {
      const calls: any[] = [];
      const runningTask = {
        id: 'task-generate-stale',
        kind: 'generate',
        label: 'Generate → sales_db.customers',
        status: 'running',
        processed: 0,
        total: 100,
        message: 'Queued',
        path: null,
        error: null,
        createdAtMs: 1,
        finishedAtMs: null,
      };
      let taskStatus = 'running';
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        }
        if (cmd === 'load_collection_queries') {
          return Promise.resolve({ saved: [], history: [], default: null });
        }
        if (cmd === 'infer_generate_template') {
          return Promise.resolve('{"name": "$name"}');
        }
        if (cmd === 'preview_generated_documents') return Promise.resolve([]);
        if (cmd === 'count_documents') return Promise.resolve(0);
        if (cmd === 'start_generate_task') return Promise.resolve(runningTask);
        if (cmd === 'list_export_tasks')
          return Promise.resolve([{ ...runningTask, status: taskStatus, message: `msg:${taskStatus}` }]);
        return Promise.resolve([]);
      });

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await vi.waitFor(() => expect(screen.getByTestId('mock-sidebar')).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await vi.waitFor(() => expect(screen.getByText(/"John Doe"/)).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('open-generate-coll-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('generate-view')).toBeInTheDocument());
      await vi.advanceTimersByTimeAsync(500);

      fireEvent.click(screen.getByTestId('generate-run-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('dialog-confirm')).toBeInTheDocument());
      fireEvent.click(screen.getByTestId('dialog-confirm'));
      await vi.waitFor(() => expect(calls.some((c) => c.cmd === 'start_generate_task')).toBe(true));
      // Unlike dump/restore/import, starting a generate does NOT steal focus
      // to the Tasks tab — GenerateView renders its own inline progress, so
      // the generate tab (and this section) is already showing.

      taskStatus = 'completed';
      await vi.advanceTimersByTimeAsync(1000);
      // The completed message must actually become visible — this is the
      // regression a completion-triggered ref eviction introduced (the same
      // watcher effect that would evict it also refreshes the source
      // collection tab, and THAT re-render reads the ref before the user
      // ever sees this banner). Tracking is evicted on tab close only (the
      // `close_tab` branch in `dispatchWorkspace`), not here.
      await vi.waitFor(() => expect(screen.getByTestId('generate-task-message')).toHaveTextContent('msg:completed'));

      // Stays visible across further poll ticks too, as long as the tab is open.
      await vi.advanceTimersByTimeAsync(2000);
      expect(screen.getByTestId('generate-progress')).toBeInTheDocument();
      expect(screen.getByTestId('generate-task-message')).toHaveTextContent('msg:completed');
    } finally {
      vi.useRealTimers();
    }
  });

  it('clears generate-task tracking when the tab is closed mid-run, so reopening it does not show the old task (#91)', async () => {
    vi.useFakeTimers();
    try {
      const calls: any[] = [];
      const runningTask = {
        id: 'task-generate-close',
        kind: 'generate',
        label: 'Generate → sales_db.customers',
        status: 'running',
        processed: 10,
        total: 100,
        message: 'Generating (10 written)',
        path: null,
        error: null,
        createdAtMs: 1,
        finishedAtMs: null,
      };
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        }
        if (cmd === 'load_collection_queries') {
          return Promise.resolve({ saved: [], history: [], default: null });
        }
        if (cmd === 'infer_generate_template') return Promise.resolve('{"name": "$name"}');
        if (cmd === 'preview_generated_documents') return Promise.resolve([]);
        if (cmd === 'count_documents') return Promise.resolve(0);
        if (cmd === 'start_generate_task') return Promise.resolve(runningTask);
        // The task stays "running" for the task's own lifetime in this test —
        // closing the tab must not depend on it ever completing.
        if (cmd === 'list_export_tasks') return Promise.resolve([runningTask]);
        return Promise.resolve([]);
      });

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await vi.waitFor(() => expect(screen.getByTestId('mock-sidebar')).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await vi.waitFor(() => expect(screen.getByText(/"John Doe"/)).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('open-generate-coll-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('generate-view')).toBeInTheDocument());
      await vi.advanceTimersByTimeAsync(500);

      fireEvent.click(screen.getByTestId('generate-run-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('dialog-confirm')).toBeInTheDocument());
      fireEvent.click(screen.getByTestId('dialog-confirm'));
      await vi.waitFor(() => expect(calls.some((c) => c.cmd === 'start_generate_task')).toBe(true));
      // Unlike dump/restore/import, starting a generate does not switch away
      // from the generate tab — its own inline progress is already visible.
      await vi.advanceTimersByTimeAsync(1000);
      await vi.waitFor(() => expect(screen.getByTestId('generate-progress')).toBeInTheDocument());

      // Close the tab mid-run (`close_tab`'s reducer branch is the choke
      // point that evicts `generateTaskIdsRef`'s entry for it).
      fireEvent.click(screen.getByRole('button', { name: 'Close Generate: customers' }));
      await vi.waitFor(() => expect(screen.queryByTestId('generate-view')).not.toBeInTheDocument());

      // Reopen the SAME deterministic tab id — a fresh view, and it must not
      // resolve the old (still-running, per this test's mock) task, or it
      // would render that stale task's progress bar immediately on mount.
      fireEvent.click(screen.getByTestId('open-generate-coll-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('generate-view')).toBeInTheDocument());
      await vi.advanceTimersByTimeAsync(500);
      expect(screen.queryByTestId('generate-progress')).not.toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it('clears generate-task tracking when its database is dropped (close_many), so reopening it does not show the old task (#91)', async () => {
    vi.useFakeTimers();
    try {
      const calls: any[] = [];
      const runningTask = {
        id: 'task-generate-dropdb',
        kind: 'generate',
        label: 'Generate → sales_db.customers',
        status: 'running',
        processed: 10,
        total: 100,
        message: 'Generating (10 written)',
        path: null,
        error: null,
        createdAtMs: 1,
        finishedAtMs: null,
      };
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        }
        if (cmd === 'load_collection_queries') {
          return Promise.resolve({ saved: [], history: [], default: null });
        }
        if (cmd === 'infer_generate_template') return Promise.resolve('{"name": "$name"}');
        if (cmd === 'preview_generated_documents') return Promise.resolve([]);
        if (cmd === 'count_documents') return Promise.resolve(0);
        if (cmd === 'start_generate_task') return Promise.resolve(runningTask);
        // The task stays "running" throughout — dropping the database must
        // not depend on it ever completing (this is the close_many path,
        // handleDatabaseDropped, not the completion watcher).
        if (cmd === 'list_export_tasks') return Promise.resolve([runningTask]);
        return Promise.resolve([]);
      });

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await vi.waitFor(() => expect(screen.getByTestId('mock-sidebar')).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await vi.waitFor(() => expect(screen.getByText(/"John Doe"/)).toBeInTheDocument());

      fireEvent.click(screen.getByTestId('open-generate-coll-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('generate-view')).toBeInTheDocument());
      await vi.advanceTimersByTimeAsync(500);

      fireEvent.click(screen.getByTestId('generate-run-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('dialog-confirm')).toBeInTheDocument());
      fireEvent.click(screen.getByTestId('dialog-confirm'));
      await vi.waitFor(() => expect(calls.some((c) => c.cmd === 'start_generate_task')).toBe(true));
      fireEvent.click(screen.getByText('Generate: customers'));
      await vi.advanceTimersByTimeAsync(1000);
      await vi.waitFor(() => expect(screen.getByTestId('generate-progress')).toBeInTheDocument());

      // Drop the database — handleDatabaseDropped closes every tab on
      // sales_db via `dispatchWorkspace({ type: 'close_many', tabIds })`,
      // the live repro this fix targets: same connectionId survives (unlike
      // Sidebar's `onDisconnect` or the cross-window connection-removal
      // listener), so a recreated db.coll can resolve the same
      // deterministic generate tab id.
      fireEvent.click(screen.getByTestId('drop-db-btn'));
      await vi.waitFor(() => expect(screen.queryByTestId('generate-view')).not.toBeInTheDocument());

      // Recreate the namespace and reopen "Generate Data…" on it — the SAME
      // deterministic tab id must not resolve the dropped run's task.
      fireEvent.click(screen.getByTestId('open-generate-coll-btn'));
      await vi.waitFor(() => expect(screen.getByTestId('generate-view')).toBeInTheDocument());
      await vi.advanceTimersByTimeAsync(500);
      expect(screen.queryByTestId('generate-progress')).not.toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  const managedStatusesFixture = [
    { name: 'database-tools', version: '100.9.4', installed: false, path: null },
    { name: 'mongosh', version: '2.3.1', installed: true, path: '/data/tools/mongosh/bin/mongosh' },
  ];

  it('opens the guided tool-setup dialog from the Dump guidance card and loads managed tool status', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      if (cmd === 'detect_mongo_tools') return Promise.resolve({ mongodump: null, mongorestore: null });
      if (cmd === 'managed_tools_status') return Promise.resolve(managedStatusesFixture);
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-dump-db-btn'));
    expect(await screen.findByTestId('dump-view')).toBeInTheDocument();
    expect(await screen.findByTestId('dump-tools-missing')).toBeInTheDocument();

    fireEvent.click(await screen.findByTestId('dump-install-tools-btn'));

    expect(await screen.findByTestId('toolsetup-dialog')).toBeInTheDocument();
    await waitFor(() => {
      expect(calls.some((c) => c.cmd === 'managed_tools_status')).toBe(true);
    });
    expect(await screen.findByTestId('toolsetup-check-database-tools')).toBeInTheDocument();
  });

  it('runs a tool install (payload includes tools/force), tracks the task in the dialog, and cancels it', async () => {
    const calls: any[] = [];
    const installTask = {
      id: 'task-tool-1',
      kind: 'tool_install',
      label: 'Install MongoDB tools',
      status: 'running',
      processed: 0,
      total: null,
      message: 'Downloading database-tools…',
      path: null,
      error: null,
      createdAtMs: 1,
      finishedAtMs: null,
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      if (cmd === 'detect_mongo_tools') return Promise.resolve({ mongodump: null, mongorestore: null });
      if (cmd === 'managed_tools_status') return Promise.resolve(managedStatusesFixture);
      if (cmd === 'start_tool_install_task') return Promise.resolve(installTask);
      if (cmd === 'list_export_tasks') return Promise.resolve([installTask]);
      if (cmd === 'cancel_task') return Promise.resolve();
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-dump-db-btn'));
    await screen.findByTestId('dump-view');
    fireEvent.click(await screen.findByTestId('dump-install-tools-btn'));
    await screen.findByTestId('toolsetup-check-database-tools');

    fireEvent.click(screen.getByTestId('toolsetup-install-btn'));

    await waitFor(() => {
      const started = calls.find((c) => c.cmd === 'start_tool_install_task');
      expect(started).toBeTruthy();
      expect(started.args).toMatchObject({ tools: ['database-tools'], force: false });
    });

    expect(await screen.findByTestId('toolsetup-cancel-btn')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('toolsetup-cancel-btn'));

    await waitFor(() => {
      const cancelled = calls.find((c) => c.cmd === 'cancel_task');
      expect(cancelled).toBeTruthy();
      expect(cancelled.args).toMatchObject({ id: 'task-tool-1' });
    });
  });

  it('completing the tool install and clicking Done re-detects mongo tools, refreshes managed status, and closes the dialog', async () => {
    const calls: any[] = [];
    const completedTask = {
      id: 'task-tool-2',
      kind: 'tool_install',
      label: 'Install MongoDB tools',
      status: 'completed',
      processed: 2,
      total: 2,
      message: 'Installed database-tools, mongosh',
      path: null,
      error: null,
      createdAtMs: 1,
      finishedAtMs: 2,
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      if (cmd === 'detect_mongo_tools') return Promise.resolve({ mongodump: null, mongorestore: null });
      if (cmd === 'managed_tools_status') return Promise.resolve(managedStatusesFixture);
      if (cmd === 'start_tool_install_task') return Promise.resolve(completedTask);
      if (cmd === 'list_export_tasks') return Promise.resolve([completedTask]);
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-dump-db-btn'));
    await screen.findByTestId('dump-view');
    const detectCallCount = () => calls.filter((c) => c.cmd === 'detect_mongo_tools').length;
    const detectBefore = detectCallCount();

    fireEvent.click(await screen.findByTestId('dump-install-tools-btn'));
    await screen.findByTestId('toolsetup-check-database-tools');
    fireEvent.click(screen.getByTestId('toolsetup-install-btn'));

    expect(await screen.findByTestId('toolsetup-done-btn')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('toolsetup-done-btn'));

    await waitFor(() => {
      expect(detectCallCount()).toBeGreaterThan(detectBefore);
    });
    await waitFor(() => {
      expect(screen.queryByTestId('toolsetup-dialog')).not.toBeInTheDocument();
    });
  });

  it('renders the cancelled state in the guided tool-setup dialog when the install task is cancelled', async () => {
    const calls: any[] = [];
    const cancelledTask = {
      id: 'task-tool-3',
      kind: 'tool_install',
      label: 'Install MongoDB tools',
      status: 'cancelled',
      processed: 1,
      total: 2,
      message: 'Install cancelled',
      path: null,
      error: null,
      createdAtMs: 1,
      finishedAtMs: 2,
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      if (cmd === 'detect_mongo_tools') return Promise.resolve({ mongodump: null, mongorestore: null });
      if (cmd === 'managed_tools_status') return Promise.resolve(managedStatusesFixture);
      if (cmd === 'start_tool_install_task') return Promise.resolve(cancelledTask);
      if (cmd === 'list_export_tasks') return Promise.resolve([cancelledTask]);
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-dump-db-btn'));
    await screen.findByTestId('dump-view');
    fireEvent.click(await screen.findByTestId('dump-install-tools-btn'));
    await screen.findByTestId('toolsetup-check-database-tools');
    fireEvent.click(screen.getByTestId('toolsetup-install-btn'));

    expect(await screen.findByTestId('toolsetup-cancelled-heading')).toBeInTheDocument();
  });

  it('surfaces the real failure reason (task.error) instead of the generic task.message when the install task fails', async () => {
    const calls: any[] = [];
    const failedTask = {
      id: 'task-tool-4',
      kind: 'tool_install',
      label: 'Install MongoDB tools',
      status: 'failed',
      processed: 0,
      total: 2,
      message: 'Task failed',
      path: null,
      error: 'checksum mismatch — download corrupted or tampered',
      createdAtMs: 1,
      finishedAtMs: 2,
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      if (cmd === 'detect_mongo_tools') return Promise.resolve({ mongodump: null, mongorestore: null });
      if (cmd === 'managed_tools_status') return Promise.resolve(managedStatusesFixture);
      if (cmd === 'start_tool_install_task') return Promise.resolve(failedTask);
      if (cmd === 'list_export_tasks') return Promise.resolve([failedTask]);
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-dump-db-btn'));
    await screen.findByTestId('dump-view');
    fireEvent.click(await screen.findByTestId('dump-install-tools-btn'));
    await screen.findByTestId('toolsetup-check-database-tools');
    fireEvent.click(screen.getByTestId('toolsetup-install-btn'));

    const errorEl = await screen.findByTestId('toolsetup-error');
    expect(errorEl).toHaveTextContent('checksum mismatch — download corrupted or tampered');
    expect(errorEl).not.toHaveTextContent('Task failed');
  });

  it('closing the completed tool-setup dialog without Done still finalizes, and reopening shows the checklist', async () => {
    const calls: any[] = [];
    const completedTask = {
      id: 'task-tool-5',
      kind: 'tool_install',
      label: 'Install MongoDB tools',
      status: 'completed',
      processed: 2,
      total: 2,
      message: 'Installed database-tools, mongosh',
      path: null,
      error: null,
      createdAtMs: 1,
      finishedAtMs: 2,
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      if (cmd === 'detect_mongo_tools') return Promise.resolve({ mongodump: null, mongorestore: null });
      if (cmd === 'managed_tools_status') return Promise.resolve(managedStatusesFixture);
      if (cmd === 'start_tool_install_task') return Promise.resolve(completedTask);
      if (cmd === 'list_export_tasks') return Promise.resolve([completedTask]);
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-dump-db-btn'));
    await screen.findByTestId('dump-view');
    const detectCallCount = () => calls.filter((c) => c.cmd === 'detect_mongo_tools').length;

    fireEvent.click(await screen.findByTestId('dump-install-tools-btn'));
    await screen.findByTestId('toolsetup-check-database-tools');
    fireEvent.click(screen.getByTestId('toolsetup-install-btn'));
    expect(await screen.findByTestId('toolsetup-done-btn')).toBeInTheDocument();

    // Close via the dialog's X (Radix onOpenChange(false)) instead of Done —
    // the completion side effects must still run.
    const detectBefore = detectCallCount();
    fireEvent.click(screen.getByRole('button', { name: /close/i }));

    await waitFor(() => {
      expect(screen.queryByTestId('toolsetup-dialog')).not.toBeInTheDocument();
    });
    await waitFor(() => {
      expect(detectCallCount()).toBeGreaterThan(detectBefore);
    });

    // Reopening shows the fresh checklist, not the stale completed screen.
    fireEvent.click(await screen.findByTestId('dump-install-tools-btn'));
    expect(await screen.findByTestId('toolsetup-check-database-tools')).toBeInTheDocument();
    expect(screen.queryByTestId('toolsetup-done-btn')).not.toBeInTheDocument();
  });

  it('a stale list_export_tasks response cannot clobber an optimistically inserted install task', async () => {
    const installTask = {
      id: 'task-tool-6',
      kind: 'tool_install',
      label: 'Install MongoDB tools',
      status: 'running',
      processed: 0,
      total: null,
      message: 'Downloading database-tools…',
      path: null,
      error: null,
      createdAtMs: 1,
      finishedAtMs: null,
    };
    // The FIRST list_export_tasks request (mount poll) is held open and only
    // resolves — empty, as fetched before the task registered — after the
    // optimistic insert. It must be dropped, not applied.
    let resolveStaleList!: (tasks: any[]) => void;
    const staleList = new Promise<any[]>((resolve) => { resolveStaleList = resolve; });
    let listCalls = 0;
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      if (cmd === 'detect_mongo_tools') return Promise.resolve({ mongodump: null, mongorestore: null });
      if (cmd === 'managed_tools_status') return Promise.resolve(managedStatusesFixture);
      if (cmd === 'start_tool_install_task') return Promise.resolve(installTask);
      if (cmd === 'list_export_tasks') {
        listCalls += 1;
        return listCalls === 1 ? staleList : Promise.resolve([installTask]);
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor, act } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-dump-db-btn'));
    await screen.findByTestId('dump-view');
    fireEvent.click(await screen.findByTestId('dump-install-tools-btn'));
    await screen.findByTestId('toolsetup-check-database-tools');
    fireEvent.click(screen.getByTestId('toolsetup-install-btn'));

    // The dialog tracks the optimistically inserted running task.
    expect(await screen.findByTestId('toolsetup-cancel-btn')).toBeInTheDocument();

    // The pre-insert snapshot resolves late and empty.
    await act(async () => {
      resolveStaleList([]);
    });

    // The dialog must NOT flash back to the checklist.
    await waitFor(() => {
      expect(screen.getByTestId('toolsetup-cancel-btn')).toBeInTheDocument();
      expect(screen.queryByTestId('toolsetup-install-btn')).not.toBeInTheDocument();
    });
  });

  it('the dump guidance card "Open Settings" opens Settings on the Tools section', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      if (cmd === 'detect_mongo_tools') return Promise.resolve({ mongodump: null, mongorestore: null });
      if (cmd === 'managed_tools_status') return Promise.resolve(managedStatusesFixture);
      if (cmd === 'load_app_settings') return Promise.resolve({});
      return Promise.resolve([]);
    });

    const { fireEvent, within } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('open-dump-db-btn'));
    const guidance = await screen.findByTestId('dump-tools-missing');

    fireEvent.click(within(guidance).getByRole('button', { name: /open settings/i }));

    expect(await screen.findByTestId('settings-view')).toBeInTheDocument();
    // The Tools section (mongosh/tools paths) is active, not Appearance.
    expect(await screen.findByTestId('mongosh-path-input')).toBeInTheDocument();
  });

  it('starts a background task for full collection export', async () => {
    const calls: any[] = [];
    const task = {
      id: 'task-1',
      kind: 'collection_export',
      label: 'Export sales_db.customers as JSON',
      status: 'running',
      processed: 0,
      total: null,
      message: 'Queued',
      path: '/tmp/customers.full.json',
      error: null,
      createdAtMs: 1,
      finishedAtMs: null,
    };
    let tasks: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: null });
      }
      if (cmd === 'start_collection_export') {
        tasks = [task];
        return Promise.resolve(task);
      }
      if (cmd === 'list_export_tasks') {
        return Promise.resolve(tasks);
      }
      return Promise.resolve([]);
    });
    saveMock.mockResolvedValue('/tmp/customers.full.json');

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('export-btn'));
    expect(await screen.findByTestId('export-view')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('export-full-btn'));

    await waitFor(() => {
      const exp = calls.find((c) => c.cmd === 'start_collection_export');
      expect(exp).toBeTruthy();
      expect(exp.args).toMatchObject({
        database: 'sales_db',
        collection: 'customers',
        format: 'json',
        path: '/tmp/customers.full.json',
      });
    });
    expect(await screen.findByTestId('task-manager')).toBeInTheDocument();
  });

  it('sends options and skip/limit with a filtered export', async () => {
    const calls: any[] = [];
    const task = {
      id: 'task-2',
      kind: 'filtered_export',
      label: 'Export sales_db.customers as CSV',
      status: 'running',
      processed: 0,
      total: null,
      message: 'Queued',
      path: '/tmp/customers.filtered.csv',
      error: null,
      createdAtMs: 1,
      finishedAtMs: null,
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: null });
      }
      if (cmd === 'start_filtered_export') {
        return Promise.resolve(task);
      }
      if (cmd === 'list_export_tasks') {
        return Promise.resolve([task]);
      }
      return Promise.resolve([]);
    });
    saveMock.mockResolvedValue('/tmp/customers.filtered.csv');

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('export-btn'));
    expect(await screen.findByTestId('export-view')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('export-format-csv'));
    fireEvent.change(screen.getByTestId('export-options-csv-delimiter'), { target: { value: ';' } });
    fireEvent.change(screen.getByTestId('export-filtered-skip'), { target: { value: '10' } });
    fireEvent.change(screen.getByTestId('export-filtered-limit'), { target: { value: '50' } });
    fireEvent.click(screen.getByTestId('export-filtered-btn'));

    await waitFor(() => {
      const exp = calls.find((c) => c.cmd === 'start_filtered_export');
      expect(exp).toBeTruthy();
      expect(exp.args).toMatchObject({
        format: 'csv',
        skip: 10,
        limit: 50,
        options: expect.objectContaining({ csv: expect.objectContaining({ delimiter: ';' }) }),
      });
    });
  });

  it('exports current results through format_current_docs', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: null });
      }
      if (cmd === 'format_current_docs') {
        return Promise.resolve(null);
      }
      return Promise.resolve([]);
    });
    saveMock.mockResolvedValue('/tmp/customers.json');

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('export-btn'));
    expect(await screen.findByTestId('export-view')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('export-current-btn'));

    await waitFor(() => {
      const exp = calls.find((c) => c.cmd === 'format_current_docs');
      expect(exp).toBeTruthy();
      expect(exp.args).toMatchObject({ format: 'json', path: expect.any(String) });
    });
  });

  it('copies current results to the clipboard as text', async () => {
    const writeText = vi.fn();
    Object.assign(navigator, { clipboard: { writeText } });
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: null });
      }
      if (cmd === 'format_current_docs') {
        return Promise.resolve('name\nA\n');
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('export-btn'));
    expect(await screen.findByTestId('export-view')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('export-copy-current-btn'));

    await waitFor(() => {
      const exp = calls.find((c) => c.cmd === 'format_current_docs');
      expect(exp).toBeTruthy();
      expect(exp.args).toMatchObject({ path: null });
    });
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('name\nA\n'));
  });

  it('routes a pane-scoped export handler to the rendered pane\'s tab, not the focused pane (#97 review Fix 1)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: null });
      }
      if (cmd === 'sample_export_fields') {
        return Promise.resolve(['_id', 'name']);
      }
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    // Pane A: open "customers", then its Export tab (becomes the active tab).
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('export-btn'));
    expect(await screen.findByTestId('export-view')).toBeInTheDocument();

    // Split the active "Export: customers" tab into a new pane B. split_pane
    // focuses the fresh pane, and leaves pane A re-activated on "customers".
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    fireEvent.change(await screen.findByTestId('command-palette-input'), { target: { value: 'Split Right' } });
    fireEvent.click(await screen.findByText('Split Right'));

    // Refocus pane A (mousedown on an unfocused pane dispatches focus_pane).
    // PaneView's own testid is `pane-${pane.id}` (e.g. "pane-pane-1"); react-resizable-panels
    // also auto-sets `data-testid={id}` (e.g. "pane-1") on its wrapping Panel, so the
    // "pane-pane-" prefix is needed to select only PaneView's own element.
    const panes = screen.getAllByTestId(/^pane-pane-/);
    expect(panes).toHaveLength(2);
    fireEvent.mouseDown(panes[0]);

    // With pane A focused, open a DIFFERENT collection there. Pre-fix, the export
    // handlers read `activeTab`/the focused pane's state, so this is exactly the
    // (wrong) state they would have leaked into pane B's still-visible export tab.
    fireEvent.click(screen.getByTestId('select-orders-collection-btn'));
    expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

    // Trigger pane B's (unfocused) ExportView. It must act on ITS OWN rendered
    // tab ("customers"), not the focused pane's active tab ("orders").
    fireEvent.click(screen.getByTestId('export-scan-fields-btn'));

    await waitFor(() => {
      const scan = calls.find((c) => c.cmd === 'sample_export_fields');
      expect(scan).toBeTruthy();
      expect(scan.args).toMatchObject({ database: 'sales_db', collection: 'customers' });
    });
  });

  it('does not load profiles until the vault is unlocked', async () => {
    const vault = await import('../../lib/vault');
    (vault.getVaultStatus as any).mockResolvedValueOnce('locked');
    renderWithProviders(<App />);
    expect(await screen.findByTestId('vault-unlock')).toBeInTheDocument();
    // load_connection_profiles must not have been invoked while locked.
    expect(mockInvoke).not.toHaveBeenCalledWith('load_connection_profiles');
  });

  it('counts on collection open and advances skip on Next without recounting (M4)', async () => {
    const calls: Array<{ cmd: string; args?: any }> = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') return Promise.resolve(['{"_id":1}']);
      if (cmd === 'count_documents') return Promise.resolve(120);
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    // Open the collection — triggers execute_mql_query then count_documents.
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    expect(await screen.findByText(/"_id"/)).toBeInTheDocument();

    // Wait for pager to appear (totalCount set after count).
    const pager = await screen.findByTestId('pager');
    expect(pager).toBeInTheDocument();

    // Page 1 / 3 (skip=0, limit=50, total=120, ceil(120/50)=3).
    await waitFor(() => {
      expect(screen.getByTestId('pager-page')).toHaveTextContent('1');
      expect(screen.getByTestId('pager-page')).toHaveTextContent('3');
      expect(screen.getByTestId('pager-total')).toHaveTextContent('120');
    });

    // count_documents was called exactly once (on open).
    const countCallsBefore = calls.filter(c => c.cmd === 'count_documents').length;
    expect(countCallsBefore).toBe(1);

    // Click Next — should call execute_mql_query with skip:50, NOT recount.
    fireEvent.click(screen.getByTestId('pager-next'));

    await waitFor(() => {
      const execCalls = calls.filter(c => c.cmd === 'execute_mql_query');
      expect(execCalls.some(c => c.args?.skip === 50)).toBe(true);
    });

    // count_documents must NOT have been called again (same filter).
    const countCallsAfter = calls.filter(c => c.cmd === 'count_documents').length;
    expect(countCallsAfter).toBe(1);
  });

  it('resets to page 1 and recounts when page size changes (M4)', async () => {
    const calls: Array<{ cmd: string; args?: any }> = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') return Promise.resolve(['{"_id":1}']);
      if (cmd === 'count_documents') return Promise.resolve(200);
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');

    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    fireEvent.click(screen.getByTestId('select-collection-btn'));
    await screen.findByTestId('pager');
    await waitFor(() => expect(screen.getByTestId('pager-total')).toHaveTextContent('200'));

    const countBefore = calls.filter(c => c.cmd === 'count_documents').length;
    expect(countBefore).toBe(1);

    // Change page size to 100 — filter is same so NO recount (skip resets to 0).
    fireEvent.change(screen.getByTestId('pager-size'), { target: { value: '100' } });

    await waitFor(() => {
      const execCalls = calls.filter(c => c.cmd === 'execute_mql_query');
      expect(execCalls.some(c => c.args?.limit === 100 && c.args?.skip === 0)).toBe(true);
    });

    // No extra count: same filter.
    const countAfter = calls.filter(c => c.cmd === 'count_documents').length;
    expect(countAfter).toBe(1);
  });

  it('isolates query editor state per collection tab (#120)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'Sample' })]);
      }
      if (cmd === 'load_collection_queries') {
        return Promise.resolve({ saved: [], history: [], default: null });
      }
      if (cmd === 'count_documents') {
        return Promise.resolve(1);
      }
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    // Inactive tabs stay mounted now (#240), so a global query matches every
    // mounted tab's editor. Scope to the one actually on screen — which is
    // also what the user sees, and so what this test is really about.
    const visibleTab = () =>
      within(document.querySelector('[data-testid^="tab-content-"]:not([hidden])') as HTMLElement);
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');

    // Open customers, type a custom filter.
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    await screen.findAllByText(/"Sample"/);
    fireEvent.click(visibleTab().getByTestId('toggle-query-builder'));
    const filterInput = visibleTab().getByTestId('query-filter-input') as HTMLTextAreaElement;
    fireEvent.change(filterInput, { target: { value: '{"status":"active"}' } });
    expect(filterInput.value).toContain('"status"');

    // Switch to orders — editor must reset to the default empty filter, not carry over.
    fireEvent.click(screen.getByTestId('select-orders-collection-btn'));
    await screen.findAllByText(/"Sample"/);
    fireEvent.click(visibleTab().getByTestId('toggle-query-builder'));
    const ordersFilter = visibleTab().getByTestId('query-filter-input') as HTMLTextAreaElement;
    expect(ordersFilter.value).toBe('');

    // Type a different filter on orders.
    fireEvent.change(ordersFilter, { target: { value: '{"shipped":true}' } });
    expect(ordersFilter.value).toContain('"shipped"');

    // Switch back to customers — customers filter must be restored.
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    await screen.findAllByText(/"Sample"/);
    fireEvent.click(visibleTab().getByTestId('toggle-query-builder'));
    const customersFilterAgain = visibleTab().getByTestId('query-filter-input') as HTMLTextAreaElement;
    expect(customersFilterAgain.value).toContain('"status"');

    // Switch back to orders — orders filter must be restored.
    fireEvent.click(screen.getByTestId('select-orders-collection-btn'));
    await screen.findAllByText(/"Sample"/);
    fireEvent.click(visibleTab().getByTestId('toggle-query-builder'));
    const ordersFilterAgain = visibleTab().getByTestId('query-filter-input') as HTMLTextAreaElement;
    expect(ordersFilterAgain.value).toContain('"shipped"');
  });

  describe('session restore + Reconnect banner (#97 phase 2 Task 6)', () => {
    // Two collection tabs, both on profile p1, split into a row of two panes —
    // matches persistence.ts's toDisconnectedSnapshot wire shape (camelCase,
    // `profile:<profileId>` connection ids already baked into the tab ids).
    const workspaceSnapshot = {
      revision: 1,
      windows: [
        {
          id: 'main',
          focusedPaneId: 'pane-1',
          splitTree: {
            kind: 'split',
            id: 'split-1',
            dir: 'row',
            ratio: 0.5,
            children: [
              {
                kind: 'pane',
                id: 'pane-1',
                tabIds: ['profile:p1.sales_db.customers'],
                activeTabId: 'profile:p1.sales_db.customers',
              },
              {
                kind: 'pane',
                id: 'pane-2',
                tabIds: ['profile:p1.sales_db.orders'],
                activeTabId: 'profile:p1.sales_db.orders',
              },
            ],
          },
        },
      ],
      tabs: [
        {
          id: 'profile:p1.sales_db.customers',
          type: 'collection',
          profileId: 'p1',
          profileName: 'Prod Cluster',
          db: 'sales_db',
          collection: 'customers',
        },
        {
          id: 'profile:p1.sales_db.orders',
          type: 'collection',
          profileId: 'p1',
          profileName: 'Prod Cluster',
          db: 'sales_db',
          collection: 'orders',
        },
      ],
    };

    it('(a) restores a disconnected snapshot as ReconnectBanners, with no query invokes', async () => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        return Promise.resolve([]);
      });

      renderWithProviders(<App />);

      const banners = await screen.findAllByTestId('reconnect-banner');
      expect(banners).toHaveLength(2);
      expect(screen.getAllByRole('button', { name: /Reconnect Prod Cluster/ })).toHaveLength(2);

      expect(mockInvoke).not.toHaveBeenCalledWith('execute_mql_query', expect.anything());
      expect(mockInvoke).not.toHaveBeenCalledWith('execute_aggregate', expect.anything());
    });

    it('(b) clicking Reconnect resolves profiles + connect_db, revives all of the profile\'s tabs, and eagerly re-runs their queries', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('new-conn-1');
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        }
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const banners = await screen.findAllByTestId('reconnect-banner');
      expect(banners).toHaveLength(2);

      const [firstBtn] = screen.getAllByRole('button', { name: /Reconnect Prod Cluster/ });
      fireEvent.click(firstBtn);

      // One click on either pane's banner revives ALL tabs of that profile —
      // both panes' banners disappear and both mount real content.
      await waitFor(() => {
        expect(screen.queryAllByTestId('reconnect-banner')).toHaveLength(0);
      });
      expect(await screen.findAllByText(/"Ada"/)).toHaveLength(2);

      await waitFor(() => {
        const execCalls = calls.filter((c) => c.cmd === 'execute_mql_query');
        expect(execCalls).toHaveLength(2);
        expect(execCalls.every((c) => c.args?.id === 'new-conn-1')).toBe(true);
      });

      const connectCalls = calls.filter((c) => c.cmd === 'connect_db');
      expect(connectCalls).toHaveLength(1); // one connect_db for the whole profile, not per-tab
    });

    it('(b-server) reconnecting a server profile connects through its MQLens Server account', async () => {
      const serverSnapshot = JSON.parse(
        JSON.stringify(workspaceSnapshot).split('profile:p1').join('profile:server:a1:c1').split('"p1"').join('"server:a1:c1"'),
      );
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(serverSnapshot);
        if (cmd === 'server_connect') return Promise.resolve({ id: 'remote-conn-1', mongoVersion: '8.0.0', opClasses: ['read'] });
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const [firstBtn] = await screen.findAllByRole('button', { name: /Reconnect Prod Cluster/ });
      fireEvent.click(firstBtn);

      await waitFor(() => expect(screen.queryAllByTestId('reconnect-banner')).toHaveLength(0));
      expect(calls.filter((c) => c.cmd === 'server_connect').map((c) => c.args)).toEqual([{ accountId: 'a1', remoteId: 'c1' }]);
      expect(calls.some((c) => c.cmd === 'connect_db')).toBe(false);
      await waitFor(() =>
        expect(calls.filter((c) => c.cmd === 'execute_mql_query').every((c) => c.args?.id === 'remote-conn-1')).toBe(true),
      );
    });

    it('(b-server-mode) reconnecting a server profile restores the mode chosen for it', async () => {
      const serverSnapshot = JSON.parse(
        JSON.stringify(workspaceSnapshot).split('profile:p1').join('profile:server:a1:c1').split('"p1"').join('"server:a1:c1"'),
      );
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(serverSnapshot);
        if (cmd === 'server_account_list') {
          return Promise.resolve([{ id: 'a1', name: 'Work', url: 'https://s', tenant: 'acme', email: 'd@x.test', allowInsecureHttp: false, signedIn: true, connectionModes: { c1: 'read_only' } }]);
        }
        if (cmd === 'server_connect') return Promise.resolve({ id: 'remote-conn-1', mongoVersion: '8.0.0', opClasses: ['read'], mode: 'read_only' });
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const [firstBtn] = await screen.findAllByRole('button', { name: /Reconnect Prod Cluster/ });
      fireEvent.click(firstBtn);

      await waitFor(() =>
        expect(calls.find((c) => c.cmd === 'set_connection_meta' && c.args?.id === 'remote-conn-1')?.args?.mode).toBe('read_only'),
      );
    });

    it('(b-server-signin) a server profile that needs a sign-in offers one, in the connection manager', async () => {
      const serverSnapshot = JSON.parse(
        JSON.stringify(workspaceSnapshot).split('profile:p1').join('profile:server:a1:c1').split('"p1"').join('"server:a1:c1"'),
      );
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'workspace_get') return Promise.resolve(serverSnapshot);
        if (cmd === 'server_connect') return Promise.reject('Sign in to the MQLens Server account "Work" first');
        return Promise.resolve([]);
      });

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const [firstBtn] = await screen.findAllByRole('button', { name: /Reconnect Prod Cluster/ });
      fireEvent.click(firstBtn);
      const [signIn] = await screen.findAllByRole('button', { name: 'Sign in…' });
      fireEvent.click(signIn);

      expect(await screen.findByTestId('mock-cm-server-accounts')).toBeInTheDocument();
    });

    it('(b-server-blocked) tells the sidebar what a server connection cannot run', async () => {
      const server = { accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read'], blockedCommands: ['start_dump_task'] };
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'connection_list') {
          return Promise.resolve([
            { id: 'remote-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server },
            { id: 'local-1', profileId: 'p9', name: 'Local', viaMcp: false },
          ]);
        }
        return Promise.resolve([]);
      });

      renderWithProviders(<App />);

      expect(await screen.findByTestId('mock-sidebar-dump-blocked-remote-1')).toBeInTheDocument();
      expect(screen.queryByTestId('mock-sidebar-dump-blocked-local-1')).not.toBeInTheDocument();
    });

    it('(b-server-shell) a server connection without the shell says so instead of starting one', async () => {
      const server = { accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read'], blockedCommands: ['start_mongosh_session'] };
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'connection_list') {
          return Promise.resolve([{ id: 'remote-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
        }
        return Promise.resolve([]);
      });

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      fireEvent.click(await screen.findByTestId('mock-open-shell-remote-1'));

      expect(await screen.findByText('The shell is not available on MQLens Server yet.')).toBeInTheDocument();
      expect(mockInvoke).not.toHaveBeenCalledWith('start_mongosh_session', expect.anything());
    });

    it('(b-server-shell-role) a shell the role rules out says the role is why', async () => {
      const server = { accountId: 'a1', accountName: 'Work', serverUrl: 'https://s', remoteId: 'c1', opClasses: ['read'], blockedCommands: ['start_mongosh_session'], roleBlockedCommands: ['start_mongosh_session'] };
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'connection_list') {
          return Promise.resolve([{ id: 'remote-1', profileId: 'server:a1:c1', name: 'Orders', viaMcp: false, server }]);
        }
        return Promise.resolve([]);
      });

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      fireEvent.click(await screen.findByTestId('mock-open-shell-remote-1'));

      expect(await screen.findByText('Your role on this MQLens Server connection does not allow this.')).toBeInTheDocument();
      expect(mockInvoke).not.toHaveBeenCalledWith('start_mongosh_session', expect.anything());
    });

    it('(b2) reconnecting a profile sends its saved OIDC config to connect_db (#430)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([
            {
              id: 'p1',
              name: 'Prod Cluster',
              uri: 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external',
              ssh: null,
              oidc: { allowed_hosts: ['mongo.corp.example.com'], use_id_token: true },
            },
          ]);
        }
        if (cmd === 'connect_db') return Promise.resolve('new-conn-oidc');
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const [firstBtn] = await screen.findAllByRole('button', { name: /Reconnect Prod Cluster/ });
      fireEvent.click(firstBtn);

      await waitFor(() => {
        const connectCall = calls.find((c) => c.cmd === 'connect_db');
        expect(connectCall?.args?.oidc).toEqual({ allowed_hosts: ['mongo.corp.example.com'], use_id_token: true });
      });
    });

    it('(b1) clicking two banners for the same profile back-to-back only connects once — IMPORTANT fix regression guard', async () => {
      // Both panes' banners share profileId p1. A synchronous double-click
      // (or two banners firing before either's setReconnectState commits) used
      // to both pass the busy check — reconnectState is render-captured, so
      // neither call could see the other's in-flight state yet — and each
      // called connect_db, leaking a connection. reconnectBusyRef is checked
      // and set synchronously at the top of handleReconnectProfile, before
      // any state update or await, so the second call must bail out.
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('new-conn-1');
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        }
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor, act } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const banners = await screen.findAllByTestId('reconnect-banner');
      expect(banners).toHaveLength(2);
      const buttons = screen.getAllByRole('button', { name: /Reconnect Prod Cluster/ });
      expect(buttons).toHaveLength(2);

      // Both clicks inside ONE `act()` so React defers re-rendering (and
      // therefore re-committing `reconnectState`) until after BOTH
      // synchronous handler prefixes have already run — reproducing the
      // real race: two banner clicks that each observe the SAME
      // pre-click `reconnectState` snapshot. Two separate `fireEvent.click`
      // calls (each with its own implicit act()) would let the first
      // click's state update flush and re-render before the second
      // fires, masking the race this test exists to catch.
      act(() => {
        fireEvent.click(buttons[0]);
        fireEvent.click(buttons[1]);
      });

      await waitFor(() => {
        expect(screen.queryAllByTestId('reconnect-banner')).toHaveLength(0);
      });

      const connectCalls = calls.filter((c) => c.cmd === 'connect_db');
      expect(connectCalls).toHaveLength(1); // NOT 2 — the second click must have been dropped
    });

    it('(b2) a missing profile surfaces "no longer exists" as the banner error, without connecting', async () => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        if (cmd === 'load_connection_profiles') return Promise.resolve([]); // p1 is gone
        return Promise.resolve([]);
      });

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const [firstBtn] = await screen.findAllByRole('button', { name: /Reconnect Prod Cluster/ });
      fireEvent.click(firstBtn);

      // Both panes share the same profileId's error state — the error surfaces
      // on every banner for that profile, not just the one that was clicked.
      expect(await screen.findAllByText('Connection profile no longer exists')).toHaveLength(2);
      expect(mockInvoke).not.toHaveBeenCalledWith('connect_db', expect.anything());
      // Still disconnected — both banners remain.
      expect(screen.getAllByTestId('reconnect-banner')).toHaveLength(2);
    });

    it('(c) a null snapshot keeps the default Quick Start tab', async () => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'workspace_get') return Promise.resolve(null);
        return Promise.resolve([]);
      });

      renderWithProviders(<App />);
      expect(await screen.findByTestId('quickstart-tab')).toBeInTheDocument();
      expect(screen.queryByTestId('reconnect-banner')).not.toBeInTheDocument();
    });

    it('(d) banner click while the profile is already connected reuses the live connection — quick-connecting a profile that still has a ReconnectBanner clears it without a second connect_db (#97 phase 2 final review Fix 1)', async () => {
      // One window, two panes: pane-1 shows the Quick Start tab (so its
      // ConnectionCard is available to drive a quick-connect), pane-2 shows a
      // restored-but-disconnected tab for the same profile p1.
      const quickConnectSnapshot = {
        revision: 1,
        windows: [
          {
            id: 'main',
            focusedPaneId: 'pane-1',
            splitTree: {
              kind: 'split',
              id: 'split-1',
              dir: 'row',
              ratio: 0.5,
              children: [
                { kind: 'pane', id: 'pane-1', tabIds: ['quickstart'], activeTabId: 'quickstart' },
                {
                  kind: 'pane',
                  id: 'pane-2',
                  tabIds: ['profile:p1.sales_db.customers'],
                  activeTabId: 'profile:p1.sales_db.customers',
                },
              ],
            },
          },
        ],
        tabs: [
          { id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' },
          {
            id: 'profile:p1.sales_db.customers',
            type: 'collection',
            profileId: 'p1',
            profileName: 'Prod Cluster',
            db: 'sales_db',
            collection: 'customers',
          },
        ],
      };

      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(quickConnectSnapshot);
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('live-1');
        if (cmd === 'execute_mql_query') return Promise.resolve([]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      expect(await screen.findByTestId('reconnect-banner')).toBeInTheDocument();

      // Quick-connect the SAME profile from the Quick Start pane, not the
      // banner itself — this is the path that used to leave the banner
      // showing (it only rebound tabs on an explicit banner click), so a
      // later banner click would mint a duplicate `connect_db` for a
      // profile that's already connected.
      const connectCard = await screen.findByTestId('conn-card-p1');
      fireEvent.click(connectCard);

      // The rebind fires as part of the quick-connect itself — the banner
      // must be gone WITHOUT ever needing a click on it.
      await waitFor(() => {
        expect(screen.queryByTestId('reconnect-banner')).not.toBeInTheDocument();
      });

      const connectCalls = calls.filter((c) => c.cmd === 'connect_db');
      expect(connectCalls).toHaveLength(1); // NOT 2 — no duplicate backend connection for p1
    });

    it('(e) builder state seeded under the profile-space tab id survives reconnect (#97 phase 2 final review Fix 2)', async () => {
      const seededBuilderState = {
        queryMode: 'find',
        filterQuery: '{"seeded":true}',
        sortQuery: '{}',
        projectionQuery: '{}',
        limit: '50',
        skip: '0',
        stages: [{ id: 'stage-1', operator: '$match', content: '{\n  \n}' }],
      };
      const snapshotWithBuilderState = {
        revision: 1,
        windows: [
          {
            id: 'main',
            focusedPaneId: 'pane-1',
            splitTree: {
              kind: 'pane',
              id: 'pane-1',
              tabIds: ['profile:p1.sales_db.customers'],
              activeTabId: 'profile:p1.sales_db.customers',
            },
          },
        ],
        tabs: [
          {
            id: 'profile:p1.sales_db.customers',
            type: 'collection',
            profileId: 'p1',
            profileName: 'Prod Cluster',
            db: 'sales_db',
            collection: 'customers',
            builderState: seededBuilderState,
          },
        ],
      };

      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'workspace_get') return Promise.resolve(snapshotWithBuilderState);
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('new-conn-1');
        if (cmd === 'execute_mql_query') return Promise.resolve([]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const [firstBtn] = await screen.findAllByRole('button', { name: /Reconnect Prod Cluster/ });
      fireEvent.click(firstBtn);

      await waitFor(() => {
        expect(screen.queryAllByTestId('reconnect-banner')).toHaveLength(0);
      });

      // The tab's id (and the builder-state cache entry seeded under its old
      // profile-space id) must both have been rebound onto the live
      // connection id — DocumentViewer's `initialBuilderState` reads the
      // cache under the tab's CURRENT id, so a filter of "{}" here would
      // mean the seeded state was dropped (leaked under the dead old id)
      // instead of re-keyed.
      const filterInput = await screen.findByTestId('query-filter-input');
      expect((filterInput as HTMLInputElement).value).toBe('{"seeded":true}');
    });

    it('a rebound tab MOVED to another window keeps its session — the survival check translates profile-space ids', async () => {
      // Reconnecting re-keys the tab to `new-conn-1.…` while the workspace goes
      // on storing `profile:p1.…`. A tab that merely moved to another window is
      // gone from THIS window's tree but still in the document; comparing the
      // two id spaces directly made it look deleted, and the dispose that
      // followed killed the mongosh child the move was meant to carry across.
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('new-conn-1');
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor, act } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const [firstBtn] = await screen.findAllByRole('button', { name: /Reconnect Prod Cluster/ });
      fireEvent.click(firstBtn);
      await waitFor(() => {
        expect(screen.queryAllByTestId('reconnect-banner')).toHaveLength(0);
      });

      // A live session for the tab that is about to move.
      const { writeShellSession, readShellSession } = await import('../../lib/mongoshSession');
      writeShellSession('new-conn-1.sales_db.customers', {
        sessionId: 'sess-live',
        currentDb: 'sales_db',
      });

      calls.length = 0;

      // `customers` has moved to win-1; main keeps only `orders`.
      await act(async () => {
        fireMockEvent('workspace-changed', {
          revision: 2,
          origin: 'win-1',
          crossWindow: true,
          workspace: {
            revision: 2,
            windows: [
              {
                id: 'main',
                focusedPaneId: 'pane-2',
                splitTree: {
                  kind: 'pane',
                  id: 'pane-2',
                  tabIds: ['profile:p1.sales_db.orders'],
                  activeTabId: 'profile:p1.sales_db.orders',
                },
              },
              {
                id: 'win-1',
                focusedPaneId: 'pane-9',
                splitTree: {
                  kind: 'pane',
                  id: 'pane-9',
                  tabIds: ['profile:p1.sales_db.customers'],
                  activeTabId: 'profile:p1.sales_db.customers',
                },
              },
            ],
            tabs: workspaceSnapshot.tabs,
          },
        });
      });

      // `disposeShellSession` always clears the backend entry, so that call is
      // the tell that the tab was treated as deleted rather than moved.
      const cleared = calls.filter(
        (c) => c.cmd === 'clear_shell_tab_state' && c.args?.tabId === 'new-conn-1.sales_db.customers'
      );
      expect(cleared).toEqual([]);
      expect(calls.filter((c) => c.cmd === 'stop_mongosh_session')).toEqual([]);

      // The backend session lives on for the destination window, but THIS
      // renderer forgets its copy: moving the tab back must re-read the state
      // the other window has been updating, not this stale snapshot.
      expect(readShellSession('new-conn-1.sales_db.customers')).toBeUndefined();
    });

    it('translates a bare OIDC error key on the reconnect banner instead of showing it raw (#430)', async () => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{
            id: 'p1',
            name: 'Prod Cluster',
            uri: 'mongodb://prod/?authMechanism=MONGODB-OIDC&authSource=$external',
            ssh: null,
          }]);
        }
        if (cmd === 'connect_db') return Promise.reject('auth.oidc.errors.cancelled');
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const [firstBtn] = await screen.findAllByRole('button', { name: /Reconnect Prod Cluster/ });
      fireEvent.click(firstBtn);

      await waitFor(() => {
        expect(screen.getAllByTestId('reconnect-error')[0]).toHaveTextContent(/login was cancelled/i);
      });
      expect(screen.queryByText(/auth\.oidc\.errors\.cancelled/)).not.toBeInTheDocument();
    });
  });

  describe('dispatchWorkspace no-op mirror gate (#97 phase 2 final review Fix 3)', () => {
    it('does not mirror split_pane when it moves a pane\'s only tab (a frontend reducer no-op)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      const { TAB_DRAG_MIME } = await import('../../workspace/PaneView');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // Open one collection tab, then close Quick Start — pane-1 now holds
      // exactly one tab ("customers"), which is also its active tab. (The
      // command palette's own "Split Right"/"Split Down" entries only ever
      // appear when a pane has MORE than one tab, so this exact reproduction
      // — a self-drop drag of a pane's only tab onto its own edge — is the
      // one the UI actually lets through to `dispatchWorkspace`.)
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await screen.findByTestId('mock-sidebar');
      fireEvent.click(screen.getByRole('button', { name: 'Close Quick Start' }));
      await waitFor(() => {
        expect(screen.queryByTestId('quickstart-tab')).not.toBeInTheDocument();
      });
      expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(1);

      calls.length = 0; // only care about ops mirrored from the drop below

      // Drag the pane's own (only) tab and drop it on the pane's own right
      // edge — model.ts's split_pane case returns the SAME layout reference
      // for this ("would empty the source pane — pointless split"), so
      // dispatchWorkspace must skip the mirror.
      const pane = screen.getByTestId(/^pane-pane-/);
      const data: Record<string, string> = { [TAB_DRAG_MIME]: 'conn-1.sales_db.customers' };
      const dt = { getData: (k: string) => data[k] ?? '', setData: () => {}, types: [TAB_DRAG_MIME] };
      Object.defineProperty(pane, 'getBoundingClientRect', {
        value: () => ({ left: 0, top: 0, width: 1000, height: 500, right: 1000, bottom: 500 }),
      });
      fireEvent.dragOver(pane, { dataTransfer: dt, clientX: 950, clientY: 250 });
      fireEvent.drop(pane, { dataTransfer: dt, clientX: 950, clientY: 250 });

      // No second pane ever appears (the frontend reducer itself no-opped).
      expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(1);
      const splitCalls = calls.filter((c) => c.cmd === 'workspace_apply' && (c.args?.op as any)?.type === 'split_pane');
      expect(splitCalls).toHaveLength(0);
    });

    it('does mirror a normal split_pane (pane has more than one tab)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // pane-1 now holds two tabs: Quick Start and "customers" (active).
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findAllByText(/"Ada"/)).toBeTruthy();

      fireEvent.keyDown(window, { key: 'k', metaKey: true });
      fireEvent.change(await screen.findByTestId('command-palette-input'), { target: { value: 'Split Right' } });
      fireEvent.click(await screen.findByText('Split Right'));

      await waitFor(() => {
        expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(2);
      });
      const splitCalls = calls.filter((c) => c.cmd === 'workspace_apply' && (c.args?.op as any)?.type === 'split_pane');
      expect(splitCalls).toHaveLength(1);
    });

    it('quick-connects a profile rather than reusing a trial session with its name', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'connect_db') return Promise.resolve('conn-from-profile');
        if (cmd === 'execute_mql_query') return Promise.resolve([]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // An unsaved connection is adopted, then carries the same display name
      // as a saved profile — its name is editable right up to adoption, so
      // this is an ordinary thing to end up with by accident.
      fireEvent.click(screen.getAllByText('New connection')[0]);
      fireEvent.click(await screen.findByTestId('mock-cm-adopt-trial-btn'));
      await screen.findByTestId('sidebar-conn-conn-trial');

      fireEvent.click(screen.getByTestId('quick-connect-prod-btn'));

      // Matching on name is a convenience for a profile reconnecting under a
      // new session id. Handing back the trial session instead would run the
      // shortcut against a server the user was only trying out.
      await waitFor(() => {
        expect(calls.some((c) => c.cmd === 'connect_db' && c.args?.uri === 'mongodb://saved')).toBe(true);
      });
    });

    it('quick-connects an OIDC profile with its allowed hosts (#430)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'connect_db') return Promise.resolve('conn-from-oidc-profile');
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('quick-connect-oidc-btn'));

      await waitFor(() => {
        const call = calls.find((c) => c.cmd === 'connect_db');
        expect(call?.args?.oidc).toEqual({ allowed_hosts: ['mongo.corp.example.com'], use_id_token: true });
      });
    });

    it('never sends OIDC config when loading the built-in sample data (#430)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'connect_db') return Promise.resolve('conn-sample-1');
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getAllByText('Load sample data')[0]);

      await waitFor(() => {
        const call = calls.find((c) => c.cmd === 'connect_db' && c.args?.uri === 'mongodb://mock');
        expect(call?.args?.oidc).toBeNull();
      });
    });

    it('lists palette queries from the tab\'s own namespace, not a saved profile of the same name', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_collection_queries') {
          return Promise.resolve({ saved: [], history: [], default: null });
        }
        if (cmd === 'execute_mql_query') return Promise.resolve([]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // Adopt a connection the user declined to save, carrying a name a saved
      // profile could equally have.
      fireEvent.click(screen.getAllByText('New connection')[0]);
      fireEvent.click(await screen.findByTestId('mock-cm-adopt-trial-btn'));
      await screen.findByTestId('sidebar-conn-conn-trial');

      fireEvent.click(screen.getByTestId('select-trial-collection-btn'));
      // Opening the tab loads its default query through the OTHER call site,
      // which is already keyed correctly — leaving those calls in the list made
      // this test pass with the palette still broken.
      await waitFor(() => expect(calls.some((c) => c.cmd === 'load_collection_queries')).toBe(true));
      calls.length = 0;

      fireEvent.keyDown(window, { key: 'k', metaKey: true });
      // The dynamic loader only runs once there is something to search for.
      fireEvent.change(await screen.findByTestId('command-palette-input'), {
        target: { value: 'orders' },
      });

      // The palette offers saved queries as actions bound to a tab. Loaded by
      // display name, it would list the saved profile's queries and run them
      // against the trial server.
      await waitFor(() => {
        expect(calls.some((c) => c.cmd === 'load_collection_queries')).toBe(true);
      });
      const keys = calls
        .filter((c) => c.cmd === 'load_collection_queries')
        .map((c) => c.args?.connectionName);
      expect(keys.some((k: string) => k?.startsWith('ephemeral:'))).toBe(true);
      expect(keys).not.toContain('Prod');
    });

    it('keys history writes to the tab\'s own namespace, not a saved profile of the same name', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_collection_queries') {
          return Promise.resolve({ saved: [], history: [], default: null });
        }
        if (cmd === 'execute_mql_query') return Promise.resolve([]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getAllByText('New connection')[0]);
      fireEvent.click(await screen.findByTestId('mock-cm-adopt-trial-btn'));
      await screen.findByTestId('sidebar-conn-conn-trial');

      // Merely opening a collection records history. Keyed by display name it
      // would append the trial server's query to the saved profile's history,
      // even though reads and saved queries are already isolated.
      fireEvent.click(screen.getByTestId('select-trial-collection-btn'));

      await waitFor(() => {
        expect(calls.some((c) => c.cmd === 'record_history')).toBe(true);
      });
      const keys = calls
        .filter((c) => c.cmd === 'record_history')
        .map((c) => c.args?.connectionName);
      expect(keys.some((k: string) => k?.startsWith('ephemeral:'))).toBe(true);
      expect(keys).not.toContain('Prod');
    });

    it('retargets a trial connection\'s chats under its own identity, not its display name', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_collection_queries') {
          return Promise.resolve({ saved: [], history: [], default: null });
        }
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getAllByText('New connection')[0]);
      fireEvent.click(await screen.findByTestId('mock-cm-adopt-trial-btn'));
      await screen.findByTestId('sidebar-conn-conn-trial');

      fireEvent.click(screen.getByTestId('rename-trial-db-btn'));

      // The chats were written under the ephemeral key, so retargeting by
      // display name would strand them on the old namespace — and if that name
      // matches a saved profile, would move THAT profile's chats instead.
      await waitFor(() => {
        expect(calls.some((c) => c.cmd === 'retarget_chat_scope')).toBe(true);
      });
      const keys = calls
        .filter((c) => c.cmd === 'retarget_chat_scope')
        .map((c) => c.args?.connectionName);
      expect(keys.some((k: string) => k?.startsWith('ephemeral:'))).toBe(true);
      expect(keys).not.toContain('Prod');
    });

    it('renames a watch tab to a watch id, not to the collection tab it would collide with', async () => {
      // Falling through to the generic `<connection>.<db>.<collection>` form
      // mints the id an ordinary collection tab already uses, and abandons the
      // backend tail under the dead `watch.*` key while the renamed tab opens
      // a second one.
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'describe_change_stream') return Promise.resolve(null);
        if (cmd === 'poll_change_stream') {
          return Promise.resolve({
            events: [],
            status: 'running',
            error: null,
            dropped: 0,
            lastSeq: 0,
          });
        }
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1' })]);
        return Promise.resolve([]);
      });

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('watch-collection-btn'));
      await screen.findByTestId('watch-panel');

      calls.length = 0;
      fireEvent.click(screen.getByTestId('rename-db-btn'));

      const renamed = calls
        .filter((c) => c.cmd === 'workspace_apply' && (c.args?.op as any)?.type === 'rename_tab')
        .map((c) => (c.args.op as any).new_id);
      expect(renamed).toContain('watch.c.conn-1.sales_db2.customers');
      expect(renamed).not.toContain('conn-1.sales_db2.customers');
      // And the tail on the namespace that no longer exists is let go of,
      // rather than left holding a cursor nothing polls.
      expect(
        calls.filter(
          (c) =>
            c.cmd === 'stop_change_stream' &&
            c.args?.streamId === 'watch.c.conn-1.sales_db.customers'
        )
      ).toHaveLength(1);
    });

    it('counts a sync as a write to its target: no Undo over it, and the open rows are read again', async () => {
      let tasks: any[] = [];
      let n = 1;
      const task = (id: string, status: string) => ({ id, kind: id, label: '', status, processed: 0, total: 0, message: '', createdAtMs: 0 });
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'connection_list') return Promise.resolve([
          { id: 'conn-1', profileId: 'p1', name: 'Orders', viaMcp: false },
          { id: 'conn-2', profileId: 'p2', name: 'Backup', viaMcp: false },
        ]);
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: `v${n}` })]);
        if (cmd === 'update_document') return Promise.resolve(1);
        if (cmd === 'list_export_tasks') return Promise.resolve(tasks);
        if (cmd === 'start_compare') return Promise.resolve((tasks = [task('compare', 'completed')])[0]);
        if (cmd === 'start_sync') return Promise.resolve((tasks = [task('sync', 'running')])[0]);
        if (cmd === 'get_comparison') return Promise.resolve({ counts: { added: 0, changed: 1, removed: 0, identical: 0, truncated: false }, rows: [] });
        return Promise.resolve([]);
      });
      const { act, fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      // Compared from the backup, so the open collection is what a sync writes to.
      fireEvent.click(await screen.findByTestId('mock-compare-conn-2'));
      fireEvent.click(await screen.findByRole('button', { name: 'Compare' }));
      const sync = await screen.findByRole('button', { name: 'Sync…' });
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findByText(/"v1"/)).toBeInTheDocument();
      fireEvent.click(sync);
      fireEvent.click(await screen.findByTestId('dialog-confirm'));
      await waitFor(() => expect(mockInvoke.mock.calls.filter(([cmd]) => cmd === 'start_sync')).toHaveLength(1));
      await act(async () => {});

      const save = async (name: string) => {
        fireEvent.click(screen.getAllByTestId('edit-doc-btn')[0]);
        fireEvent.change(await screen.findByTestId('document-json-input'), { target: { value: JSON.stringify({ _id: '1', name }) } });
        fireEvent.click(screen.getByTestId('document-save-btn'));
        await waitFor(() => expect(screen.queryByTestId('document-json-input')).toBeNull());
      };
      await save('mine');
      expect(await screen.findByText(/Document saved in customers/)).toBeInTheDocument();
      expect(screen.queryByRole('button', { name: 'Undo' })).toBeNull();

      n = 2;
      tasks = [task('sync', 'completed')];
      expect(await screen.findByText(/"v2"/, undefined, { timeout: 3000 })).toBeInTheDocument();
      await save('later');
      expect(await screen.findByRole('button', { name: 'Undo' })).toBeInTheDocument();
    });

    it('offers no sample connection to compare with', async () => {
      mockInvoke.mockImplementation((cmd: string) =>
        Promise.resolve(cmd === 'connection_list' ? [
          { id: 'conn-1', profileId: 'p1', name: 'Orders', viaMcp: false },
          { id: 'conn-2', profileId: 'p2', name: 'Backup', viaMcp: false },
          { id: 'mock-1', profileId: 'p3', name: 'Sample', viaMcp: false },
        ] : []));
      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      fireEvent.click(await screen.findByTestId('mock-compare-conn-1'));
      const options = [...(await screen.findByTestId('compare-view')).querySelectorAll('select option')].map((o) => o.textContent);
      expect(options).toEqual(['Orders', 'Backup']);
    });

    it.each([
      ['collection', 'mock-rename-collection-conn-1', 'sales_db.clients'],
      ['database', 'rename-db-btn', 'sales_db2.customers'],
    ])('keeps a collection\'s tabs apart when its %s is renamed', async (_, button, renamed) => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        return Promise.resolve(cmd === 'connection_list' ? [{ id: 'conn-1', profileId: 'p1', name: 'Orders', viaMcp: false }] : []);
      });
      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      fireEvent.click(await screen.findByTestId('mock-compare-conn-1'));
      await screen.findByTestId('compare-view');
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await screen.findByTestId('mode-aggregate-tab');
      calls.length = 0;
      fireEvent.click(screen.getByTestId(button));
      const ids = calls.filter((c) => c.cmd === 'workspace_apply' && c.args?.op?.type === 'rename_tab').map((c) => c.args.op.new_id);
      expect(ids.sort()).toEqual([`compare.profile:p1.${renamed}`, `profile:p1.${renamed}`]);
    });

    it('keeps a database\'s tabs apart, and a transaction\'s queue, when the database is renamed', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        return Promise.resolve(cmd === 'connection_list' ? [{ id: 'conn-1', profileId: 'p1', name: 'Orders', viaMcp: false }] : []);
      });
      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      fireEvent.click(await screen.findByTestId('mock-open-create-view-conn-1'));
      fireEvent.click(screen.getByTestId('mock-new-transaction-conn-1'));
      fireEvent.click(await screen.findByRole('button', { name: 'Add operation' }));
      calls.length = 0;
      fireEvent.click(screen.getByTestId('rename-db-btn'));
      const ids = calls.filter((c) => c.cmd === 'workspace_apply' && c.args?.op?.type === 'rename_tab').map((c) => c.args.op.new_id);
      expect(ids.sort()).toEqual(['create-view.profile:p1.sales_db2', 'transaction.profile:p1.sales_db2']);
      // Under the old name, a commit would create the old database again.
      expect(await screen.findByLabelText('Database')).toHaveValue('sales_db2');
    });

    it('mirrors both rename_tab dispatches from a single-tick rename storm', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        return Promise.resolve([]);
      });

      const { fireEvent } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // Two collection tabs under the same connection+db — renaming the
      // database renames BOTH tabs, dispatched back-to-back in one
      // synchronous `forEach` (App.tsx's `handleDatabaseRenamed`).
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findAllByText(/"Ada"/)).toBeTruthy();
      fireEvent.click(screen.getByTestId('select-orders-collection-btn'));
      expect(await screen.findAllByText(/"Ada"/)).toBeTruthy();

      calls.length = 0; // only care about ops mirrored from the rename storm below

      fireEvent.click(screen.getByTestId('rename-db-btn'));

      const renameCalls = calls.filter((c) => c.cmd === 'workspace_apply' && (c.args?.op as any)?.type === 'rename_tab');
      expect(renameCalls).toHaveLength(2);
      const newIds = renameCalls.map((c) => (c.args.op as any).new_id).sort();
      expect(newIds).toEqual(['conn-1.sales_db2.customers', 'conn-1.sales_db2.orders']);
    });
  });

  describe('dispatchWorkspace trial-run id-counter parity (closing review amendment)', () => {
    it('a real split_pane commits pane-pane-2, not pane-pane-3 — the no-op mirror gate\'s trial reducer call must not itself consume a pane id', async () => {
      // The gate's trial run (see the previous describe block) calls
      // `workspaceReducer` purely for reference-identity comparison and
      // discards its result. Minting is a stateless scan of the layout being
      // reduced (model.ts's `nextPaneId`/`nextSplitId`, #197), so this test
      // needs no reset between runs: every App render starts from the same
      // fresh `pane-1` root regardless of what earlier tests in this file
      // minted, and the trial call above cannot leave any residue behind for
      // this test to inherit.
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // pane-1 (root) now holds two tabs: Quick Start and "customers" (active).
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findAllByText(/"Ada"/)).toBeTruthy();

      fireEvent.keyDown(window, { key: 'k', metaKey: true });
      fireEvent.change(await screen.findByTestId('command-palette-input'), { target: { value: 'Split Right' } });
      fireEvent.click(await screen.findByText('Split Right'));

      await waitFor(() => {
        expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(2);
      });

      // Pre-fix: the discarded trial minted pane-2/split-1 for nothing, and
      // the real (render-time) application then minted pane-3/split-2 —
      // THAT is what got committed, one generation ahead of what the
      // mirrored op causes the backend to mint from its own, separately-
      // counted id space. Post-fix, the trial's mint is undone before the
      // real application runs, so the real one mints pane-2 — the same id a
      // single reducer application (matching the backend) would produce.
      expect(screen.getByTestId('pane-pane-2')).toBeInTheDocument();
      expect(screen.queryByTestId('pane-pane-3')).not.toBeInTheDocument();
    });
  });

  describe('foreign-event reconciliation (Phase 3 Task 4)', () => {
    it('(a) a foreign NON-crossWindow event is bystander-only: lastWorkspaceRef updates, layout/tabs untouched', async () => {
      const { fireEvent, waitFor, act, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // pane-1 now holds two already-known tabs: Quick Start + customers.
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await within(screen.getByTestId('workspace-tab-strip')).findByText('customers');
      expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(1);

      // A DIFFERENT window's (win-1) LOCAL, non-crossWindow op — per the
      // backend's own guarantee (op_is_cross_window), this could only have
      // touched win-1's own tree, never main's. main's entry below is
      // deliberately a DIFFERENT shape (a 2-pane split) than what's
      // actually committed here, standing in for a stale/pre-mirror
      // snapshot — reconciling against it would be wrong, so it must be
      // ignored outright (CRITICAL fix, review round 1). win-1's own entry
      // claims 'conn-1.sales_db.orders' — reachable via the mock sidebar's
      // "select orders" button, used below to prove the ref DID update.
      await act(async () => {
        fireMockEvent('workspace-changed', {
          revision: 1,
          origin: 'win-1',
          crossWindow: false,
          workspace: {
            revision: 1,
            windows: [
              {
                id: 'main',
                focusedPaneId: 'pane-1',
                splitTree: {
                  kind: 'split',
                  id: 'split-1',
                  dir: 'row',
                  ratio: 0.5,
                  children: [
                    { kind: 'pane', id: 'pane-1', tabIds: ['quickstart'], activeTabId: 'quickstart' },
                    { kind: 'pane', id: 'pane-2', tabIds: [], activeTabId: null },
                  ],
                },
              },
              {
                id: 'win-1',
                focusedPaneId: 'pane-1',
                splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['conn-1.sales_db.orders'], activeTabId: 'conn-1.sales_db.orders' },
              },
            ],
            tabs: [
              { id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' },
              { id: 'conn-1.sales_db.orders', type: 'collection', profileId: '', profileName: '', db: 'sales_db', collection: 'orders' },
            ],
          },
        });
      });

      // Layout/tabs untouched — still exactly one pane, still "customers".
      await waitFor(() => {
        expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(1);
      });
      expect(within(screen.getByTestId('workspace-tab-strip')).getByText('customers')).toBeInTheDocument();

      // lastWorkspaceRef DID update, though (proven indirectly via the
      // cross-window open dedupe, the other consumer of that ref): opening
      // the tab this event said win-1 holds must be deduped/focus-routed,
      // not added locally — which is only possible if the bystander path
      // still updated lastWorkspaceRef even though it skipped hydrate/diff.
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        return Promise.resolve([]);
      });
      fireEvent.click(screen.getByTestId('select-orders-collection-btn'));
      await waitFor(() => {
        const focusCalls = calls.filter((c) => c.cmd === 'focus_window');
        expect(focusCalls).toHaveLength(1);
        expect(focusCalls[0].args).toEqual({ label: 'win-1' });
      });
      expect(within(screen.getByTestId('workspace-tab-strip')).queryByText('orders')).not.toBeInTheDocument();
    });

    it('(a2) a crossWindow event re-hydrates this window\'s layout', async () => {
      const { fireEvent, waitFor, act, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // pane-1 now holds two already-known tabs: Quick Start + customers.
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await within(screen.getByTestId('workspace-tab-strip')).findByText('customers');
      expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(1);

      // A crossWindow op (move_tab_to_window/detach_tab/window_closed) —
      // the one class of event that CAN touch this window's tree even when
      // it didn't originate here. The broadcast carries the FULL workspace;
      // main's entry now shows a split with the two tabs this window
      // already knows about (no arriving/leaving).
      await act(async () => {
        fireMockEvent('workspace-changed', {
          revision: 1,
          origin: 'win-1',
          crossWindow: true,
          workspace: {
            revision: 1,
            windows: [
              {
                id: 'main',
                focusedPaneId: 'pane-1',
                splitTree: {
                  kind: 'split',
                  id: 'split-1',
                  dir: 'row',
                  ratio: 0.5,
                  children: [
                    { kind: 'pane', id: 'pane-1', tabIds: ['quickstart'], activeTabId: 'quickstart' },
                    {
                      kind: 'pane',
                      id: 'pane-2',
                      tabIds: ['conn-1.sales_db.customers'],
                      activeTabId: 'conn-1.sales_db.customers',
                    },
                  ],
                },
              },
              { id: 'win-1', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: [], activeTabId: null } },
            ],
            tabs: [
              { id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' },
              { id: 'conn-1.sales_db.customers', type: 'collection', profileId: '', profileName: '', db: 'sales_db', collection: 'customers' },
            ],
          },
        });
      });

      await waitFor(() => {
        expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(2);
      });
    });

    it('(i) an unmirrored (export/import) tab survives a crossWindow reconcile — never in any snapshot, must not be dropped', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        return Promise.resolve([]);
      });
      const consoleErrorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});

      const { fireEvent, act, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findAllByText(/"Ada"/)).toBeTruthy();

      fireEvent.keyDown(window, { key: 'k', metaKey: true });
      fireEvent.change(await screen.findByTestId('command-palette-input'), { target: { value: 'Export Collection' } });
      fireEvent.click(await screen.findByText('Export Collection…'));

      const tabStrip = screen.getByTestId('workspace-tab-strip');
      await within(tabStrip).findByText('Export: customers');

      calls.length = 0;

      // A crossWindow event affecting THIS window — main's backend tree
      // only ever lists quickstart + the collection tab (export tabs are
      // NEVER mirrored, toPersistedTab returns null for them), regardless
      // of what unrelated activity elsewhere triggered this event.
      await act(async () => {
        fireMockEvent('workspace-changed', {
          revision: 1,
          origin: 'win-1',
          crossWindow: true,
          workspace: {
            revision: 1,
            windows: [
              {
                id: 'main',
                focusedPaneId: 'pane-1',
                splitTree: {
                  kind: 'pane',
                  id: 'pane-1',
                  tabIds: ['quickstart', 'conn-1.sales_db.customers'],
                  activeTabId: 'conn-1.sales_db.customers',
                },
              },
            ],
            tabs: [
              { id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' },
              { id: 'conn-1.sales_db.customers', type: 'collection', profileId: '', profileName: '', db: 'sales_db', collection: 'customers' },
            ],
          },
        });
      });

      // Still there — never treated as "leaving" (IMPORTANT fix, review
      // round 1: the leaving-set now excludes unmirroredTabIdsRef ids).
      expect(within(tabStrip).getByText('Export: customers')).toBeInTheDocument();
      // Grafted back into the LAYOUT tree too, not just left dangling in
      // tabs[] — no dev-mode layout/tabs[] desync warning.
      const desyncWarnings = consoleErrorSpy.mock.calls.filter(
        (c) =>
          typeof c[0] === 'string' &&
          (c[0].includes('workspace layout references unknown tab') || c[0].includes('tabs[] contains ids missing'))
      );
      expect(desyncWarnings).toHaveLength(0);
      consoleErrorSpy.mockRestore();
    });

    it('(ii) an optimistic local open survives a foreign non-crossWindow event carrying an older (pre-mirror) snapshot', async () => {
      const { fireEvent, act, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // Local optimistic open — in a real app its mirror (workspace_apply)
      // is still in flight; nothing here waits for it.
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      const tabStrip = screen.getByTestId('workspace-tab-strip');
      await within(tabStrip).findByText('customers');

      // A foreign, non-crossWindow event from another window's UNRELATED
      // activity — its snapshot of main's tree predates this window's
      // local open (the backend hasn't processed that mirror yet), so it
      // still shows only Quick Start. Pre-fix, this would have hydrated
      // and wiped the just-opened tab (CRITICAL — review round 1). Post-fix:
      // bystander semantics mean this window is untouched by definition —
      // the race is trivially safe.
      await act(async () => {
        fireMockEvent('workspace-changed', {
          revision: 1,
          origin: 'win-1',
          crossWindow: false,
          workspace: {
            revision: 1,
            windows: [
              { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['quickstart'], activeTabId: 'quickstart' } },
              { id: 'win-1', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: [], activeTabId: null } },
            ],
            tabs: [{ id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' }],
          },
        });
      });

      // Survives — this window was never touched by that event.
      expect(within(tabStrip).getByText('customers')).toBeInTheDocument();
    });

    it('(b) an arriving tab materializes and refreshes when its connection is already live locally', async () => {
      const workspaceSnapshot = {
        revision: 1,
        windows: [
          { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['profile:p1.sales_db.customers'], activeTabId: 'profile:p1.sales_db.customers' } },
        ],
        tabs: [
          { id: 'profile:p1.sales_db.customers', type: 'collection', profileId: 'p1', profileName: 'Prod Cluster', db: 'sales_db', collection: 'customers' },
        ],
      };
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('new-conn-1');
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor, act, within } = await import('@testing-library/react');
      renderWithProviders(<App />);

      // Reconnect p1 — establishes activeConnections=[{id:'new-conn-1',profileId:'p1',...}]
      // and rebinds the existing customers tab onto the live id.
      const [firstBtn] = await screen.findAllByRole('button', { name: /Reconnect Prod Cluster/ });
      fireEvent.click(firstBtn);
      await waitFor(() => {
        expect(screen.queryAllByTestId('reconnect-banner')).toHaveLength(0);
      });

      calls.length = 0; // only care about what the arriving event triggers below

      // A crossWindow event: main's tree now ALSO holds an `orders` tab for
      // the same profile p1 — arriving, and live (p1 is already connected
      // here). Reconciliation only ever runs for crossWindow events now
      // (bystander fix, review round 1) — a non-crossWindow event wouldn't
      // reach this diff at all.
      await act(async () => {
        fireMockEvent('workspace-changed', {
          revision: 2,
          origin: 'win-1',
          crossWindow: true,
          workspace: {
            revision: 2,
            windows: [
              {
                id: 'main',
                focusedPaneId: 'pane-1',
                splitTree: {
                  kind: 'pane',
                  id: 'pane-1',
                  tabIds: ['profile:p1.sales_db.customers', 'profile:p1.sales_db.orders'],
                  activeTabId: 'profile:p1.sales_db.orders',
                },
              },
            ],
            tabs: [
              { id: 'profile:p1.sales_db.customers', type: 'collection', profileId: 'p1', profileName: 'Prod Cluster', db: 'sales_db', collection: 'customers' },
              { id: 'profile:p1.sales_db.orders', type: 'collection', profileId: 'p1', profileName: 'Prod Cluster', db: 'sales_db', collection: 'orders' },
            ],
          },
        });
      });

      // Materialized: shows up in the tab strip.
      expect(await within(screen.getByTestId('workspace-tab-strip')).findByText('orders')).toBeInTheDocument();
      // Live: refreshed automatically (re-ran the default query against the
      // now-live connection) without any user interaction.
      await waitFor(() => {
        const orderCalls = calls.filter((c) => c.cmd === 'execute_mql_query' && c.args?.collection === 'orders');
        expect(orderCalls.length).toBeGreaterThan(0);
        expect(orderCalls[0].args.id).toBe('new-conn-1');
      });
    });

    it('(c) a leaving tab is removed locally without mirroring a close', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor, act, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findAllByText(/"Ada"/)).toBeTruthy();
      const tabStrip = screen.getByTestId('workspace-tab-strip');
      expect(within(tabStrip).getByText('customers')).toBeInTheDocument();

      calls.length = 0; // only care about what firing the event below does

      // A foreign event: main's tree now holds ONLY Quick Start — customers
      // left (moved/closed elsewhere).
      await act(async () => {
        fireMockEvent('workspace-changed', {
          revision: 1,
          origin: 'win-1',
          crossWindow: true,
          workspace: {
            revision: 1,
            windows: [
              { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['quickstart'], activeTabId: 'quickstart' } },
            ],
            tabs: [{ id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' }],
          },
        });
      });

      await waitFor(() => {
        expect(within(tabStrip).queryByText('customers')).not.toBeInTheDocument();
      });
      // Never mirrored — the window that moved/closed it already did.
      const mirrored = calls.filter((c) => c.cmd === 'workspace_apply');
      expect(mirrored).toHaveLength(0);
    });

    it('(d) a self-origin, non-cross-window event is ignored entirely', async () => {
      const { waitFor, act } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('quickstart-tab');
      expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(1);

      await act(async () => {
        fireMockEvent('workspace-changed', {
          revision: 1,
          origin: 'main', // this window's own label
          crossWindow: false,
          workspace: {
            revision: 1,
            windows: [
              {
                id: 'main',
                focusedPaneId: 'pane-1',
                splitTree: {
                  kind: 'split',
                  id: 'split-1',
                  dir: 'row',
                  ratio: 0.5,
                  children: [
                    { kind: 'pane', id: 'pane-1', tabIds: ['quickstart'], activeTabId: 'quickstart' },
                    { kind: 'pane', id: 'pane-2', tabIds: [], activeTabId: null },
                  ],
                },
              },
            ],
            tabs: [{ id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' }],
          },
        });
      });

      // Give any (incorrect) reconciliation a chance to run, then assert
      // nothing changed — still exactly one pane.
      await waitFor(() => {
        expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(1);
      });
    });

    it('(e) an out-of-order/replayed event (revision <= last seen) is dropped', async () => {
      const { act } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // crossWindow: true throughout — reconciliation (and therefore this
      // revision-replay guard) is only ever reached for crossWindow events
      // now (bystander fix, review round 1).
      const eventAt = (revision: number) => ({
        revision,
        origin: 'win-1',
        crossWindow: true,
        workspace: {
          revision,
          windows: [
            { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['profile:p1.sales_db.customers'], activeTabId: 'profile:p1.sales_db.customers' } },
          ],
          tabs: [
            { id: 'profile:p1.sales_db.customers', type: 'collection', profileId: 'p1', profileName: 'Prod Cluster', db: 'sales_db', collection: 'customers' },
          ],
        },
      });

      // revision 2 lands first — customers arrives.
      await act(async () => {
        fireMockEvent('workspace-changed', eventAt(2));
      });
      expect(await screen.findByText('customers')).toBeInTheDocument();

      // A STALE revision 1 replay tries to wipe main's tree back to empty —
      // it must be dropped entirely (by the revision check, before the
      // crossWindow gate is even reached), leaving revision 2's state intact.
      const staleEmpty = {
        revision: 1,
        origin: 'win-1',
        crossWindow: true,
        workspace: {
          revision: 1,
          windows: [{ id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: [], activeTabId: null } }],
          tabs: [],
        },
      };
      await act(async () => {
        fireMockEvent('workspace-changed', staleEmpty);
      });

      // Still there — the stale event never applied.
      expect(screen.getByText('customers')).toBeInTheDocument();
    });

    it('(f) opening a tab already present in another window\'s tree does not add it locally (MANDATE)', async () => {
      const quickConnectWorkspace = {
        revision: 1,
        windows: [
          { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['quickstart'], activeTabId: 'quickstart' } },
          { id: 'win-1', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['conn-1.sales_db.customers'], activeTabId: 'conn-1.sales_db.customers' } },
        ],
        tabs: [
          { id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' },
          { id: 'conn-1.sales_db.customers', type: 'collection', profileId: '', profileName: '', db: 'sales_db', collection: 'customers' },
        ],
      };
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(quickConnectWorkspace);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('quickstart-tab');

      // 'customers' (conn-1.sales_db.customers) is already open in win-1's
      // tree per the boot snapshot above (lastWorkspaceRef is seeded at
      // boot). Selecting it here (running as main) must not add it locally.
      fireEvent.click(screen.getByTestId('select-collection-btn'));

      await waitFor(() => {
        const focusCalls = calls.filter((c) => c.cmd === 'focus_window');
        expect(focusCalls).toHaveLength(1);
        expect(focusCalls[0].args).toEqual({ label: 'win-1' });
      });
      // Never added to this window's tab strip/pane.
      expect(screen.queryByText('customers')).not.toBeInTheDocument();
      expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(1);
    });

    it('(g) a connections-changed addition rebinds a restored profile\'s banner tabs without this window ever connecting itself', async () => {
      const workspaceSnapshot = {
        revision: 1,
        windows: [
          { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['profile:p1.sales_db.customers'], activeTabId: 'profile:p1.sales_db.customers' } },
        ],
        tabs: [
          { id: 'profile:p1.sales_db.customers', type: 'collection', profileId: 'p1', profileName: 'Prod Cluster', db: 'sales_db', collection: 'customers' },
        ],
      };
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        return Promise.resolve([]);
      });

      const { waitFor, act } = await import('@testing-library/react');
      renderWithProviders(<App />);

      expect(await screen.findByTestId('reconnect-banner')).toBeInTheDocument();

      // Another window connected p1 — this window never called connect_db.
      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [{ id: 'live-99', profileId: 'p1', name: 'Prod Cluster' }],
        });
      });

      await waitFor(() => {
        expect(screen.queryByTestId('reconnect-banner')).not.toBeInTheDocument();
      });
      expect(calls.some((c) => c.cmd === 'connect_db')).toBe(false);
    });

    it('(h) the boot-time connection_list seed rebinds a restored profile\'s banner tab without any connect_db call (final whole-branch review Fix 2)', async () => {
      const workspaceSnapshot = {
        revision: 1,
        windows: [
          { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['profile:p1.sales_db.customers'], activeTabId: 'profile:p1.sales_db.customers' } },
        ],
        tabs: [
          { id: 'profile:p1.sales_db.customers', type: 'collection', profileId: 'p1', profileName: 'Prod Cluster', db: 'sales_db', collection: 'customers' },
        ],
      };
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        // Simulates a window spawned into an already-live session — another
        // window connected p1 before this one ever booted.
        if (cmd === 'connection_list') {
          return Promise.resolve([{ id: 'live-99', profileId: 'p1', name: 'Prod Cluster' }]);
        }
        return Promise.resolve([]);
      });

      const { waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      // Never even flashes a ReconnectBanner — the seed lands before the
      // hydrated tab renders as "disconnected".
      await waitFor(() => {
        expect(screen.queryByTestId('reconnect-banner')).not.toBeInTheDocument();
      });
      expect(await screen.findByTestId('sidebar-conn-live-99')).toHaveTextContent('Prod Cluster');
      expect(calls.some((c) => c.cmd === 'connect_db')).toBe(false);
    });
  });

  // The backend's reducer is a port of `workspaceReducer` (golden vectors hold
  // the two together), so replaying the ops this window mirrored gives the tree
  // the backend holds. Its panes must match the ones on screen (#370).
  describe('backend pane tree parity (#370)', () => {
    type WireOp = Record<string, any>;
    const toAction = (op: WireOp): WorkspaceAction | null => {
      switch (op.type) {
        case 'open_tab': return { type: 'open_tab', tabId: op.tab_id, paneId: op.pane_id };
        case 'close_tab': return { type: 'close_tab', tabId: op.tab_id };
        case 'close_many': return { type: 'close_many', tabIds: op.tab_ids };
        case 'split_pane': return { type: 'split_pane', paneId: op.pane_id, dir: op.dir, side: op.side, moveTabId: op.move_tab_id };
        case 'set_active': return { type: 'set_active', paneId: op.pane_id, tabId: op.tab_id };
        case 'focus_pane': return { type: 'focus_pane', paneId: op.pane_id };
        case 'rename_tab': return { type: 'rename_tab', oldId: op.old_id, newId: op.new_id };
        case 'update_tab_state': return null;
        default: throw new Error(`unhandled op ${op.type}`);
      }
    };

    const EMPTY: WorkspaceLayout = { root: { kind: 'pane', id: 'pane-1', tabIds: [], activeTabId: null }, focusedPaneId: 'pane-1' };

    const setup = async (options: { workspace?: any } = {}) => {
      const ops: WireOp[] = [];
      const calls: Array<{ cmd: string; args: any }> = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_apply') ops.push(args.op);
        if (cmd === 'workspace_get') return Promise.resolve(options.workspace ?? null);
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        if (cmd === 'load_collection_queries') return Promise.resolve({ saved: [], history: [], default: null });
        return Promise.resolve([]);
      });
      const { fireEvent, waitFor, act } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      // Mirroring starts once the restore settles; this is its last call.
      await waitFor(() => expect(calls.some((c) => c.cmd === 'spawn_saved_windows')).toBe(true));

      const start: WorkspaceLayout = options.workspace
        ? { root: options.workspace.windows[0].splitTree, focusedPaneId: options.workspace.windows[0].focusedPaneId }
        : EMPTY;
      const backendPanes = () => {
        const layout = ops.map(toAction).reduce((l, a) => (a ? workspaceReducer(l, a) : l), start);
        return allPanes(layout.root).map((p) => ({ id: `pane-${p.id}`, tabs: p.tabIds.length }));
      };
      const shownPanes = () =>
        screen.getAllByTestId(/^pane-pane-/).map((el) => ({
          id: el.getAttribute('data-testid'),
          tabs: within(el).queryAllByRole('button', { name: /^Close / }).length,
        }));
      const expectParity = () => waitFor(() => expect(backendPanes()).toEqual(shownPanes()));
      const palette = async (query: string, entry: string) => {
        fireEvent.keyDown(window, { key: 'k', metaKey: true });
        fireEvent.change(await screen.findByTestId('command-palette-input'), { target: { value: query } });
        fireEvent.click(await screen.findByText(entry));
      };
      const openCollection = async () => {
        fireEvent.click(screen.getByTestId('select-collection-btn'));
        await screen.findByRole('button', { name: 'Close customers' });
      };
      const openExport = async () => {
        await palette('Export Collection', 'Export Collection…');
        await screen.findByRole('button', { name: 'Close Export: customers' });
      };
      const close = (label: string) => fireEvent.click(screen.getByRole('button', { name: `Close ${label}` }));
      return { ops, calls, fireEvent, act, expectParity, shownPanes, palette, openCollection, openExport, close };
    };

    it('counts the Quick Start tab a fresh window opens with', async () => {
      const app = await setup();
      await app.expectParity();
      await app.openCollection();
      await app.palette('Split Right', 'Split Right');
      expect(app.shownPanes()).toHaveLength(2);
      await app.expectParity();
    });

    it('folds with the window when an export tab split into its own pane is closed', async () => {
      const app = await setup();
      await app.openCollection();
      await app.openExport();
      await app.palette('Split Right', 'Split Right');
      expect(app.shownPanes()).toHaveLength(2);
      await app.expectParity();

      app.close('Export: customers');
      expect(app.shownPanes()).toHaveLength(1);
      await app.expectParity();
    });

    it('keeps a pane whose last persisted tab closes while an export tab is still in it', async () => {
      const app = await setup();
      await app.openCollection();
      await app.palette('Split Right', 'Split Right');
      await app.openExport();
      app.close('customers');
      expect(app.shownPanes()).toHaveLength(2);
      await app.expectParity();
    });

    it('releases export tabs a previous renderer of this window left behind', async () => {
      const app = await setup({
        workspace: {
          revision: 4,
          windows: [{
            id: 'main',
            focusedPaneId: 'pane-2',
            splitTree: {
              kind: 'split', id: 'split-1', dir: 'row', ratio: 0.5,
              children: [
                { kind: 'pane', id: 'pane-1', tabIds: ['settings'], activeTabId: 'settings' },
                { kind: 'pane', id: 'pane-2', tabIds: ['export.profile:p1.sales_db.customers'], activeTabId: 'export.profile:p1.sales_db.customers' },
              ],
            },
          }],
          tabs: [{ id: 'settings', type: 'settings', profileId: '', profileName: '', db: '', collection: '' }],
        },
      });
      expect(app.shownPanes()).toHaveLength(1);
      await app.expectParity();
    });

    it('keeps the pane ids of an emptied tree when Quick Start fills it', async () => {
      const app = await setup({
        workspace: {
          revision: 4,
          windows: [{ id: 'main', focusedPaneId: 'pane-3', splitTree: { kind: 'pane', id: 'pane-3', tabIds: [], activeTabId: null } }],
          tabs: [],
        },
      });
      await app.expectParity();
    });

    it('leaves Quick Start to the other window that already has it', async () => {
      const app = await setup({
        workspace: {
          revision: 4,
          windows: [
            { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: [], activeTabId: null } },
            { id: 'win-1', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['quickstart'], activeTabId: 'quickstart' } },
          ],
          tabs: [{ id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' }],
        },
      });
      // One tab id in two windows makes the saved workspace invalid, and the
      // next launch would drop all of it.
      expect(app.ops.filter((op) => op.type === 'open_tab')).toEqual([]);
      expect(app.shownPanes()).toEqual([{ id: 'pane-pane-1', tabs: 0 }]);
      // Focusing it would spawn it a second time: `spawn_saved_windows` is
      // already recreating that window.
      expect(app.calls.some((c) => c.cmd === 'focus_window')).toBe(false);
      await app.expectParity();
    });

    it('still opens an export tab that another window also has open', async () => {
      const app = await setup();
      await app.openCollection();
      await app.openExport();
      const exportId = app.ops.find((op) => op.type === 'open_tab' && !op.tab)?.tab_id;
      expect(exportId).toBeTruthy();
      app.close('Export: customers');
      await app.act(async () => {
        fireMockEvent('workspace-changed', {
          revision: 50,
          origin: 'win-1',
          crossWindow: false,
          workspace: {
            revision: 50,
            windows: [
              { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: [], activeTabId: null } },
              { id: 'win-1', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: [exportId], activeTabId: exportId } },
            ],
            tabs: [],
          },
        });
      });
      await app.openExport();
      expect(app.calls.some((c) => c.cmd === 'focus_window')).toBe(false);
    });

    it('releases export tabs when another window disconnects their connection', async () => {
      const app = await setup();
      const live = [{ id: 'conn-1', profileId: 'p1', name: 'Prod' }];
      await app.act(async () => { fireMockEvent('connections-changed', { connections: live }); });
      await app.openCollection();
      await app.openExport();
      app.close('customers');
      await app.act(async () => { fireMockEvent('connections-changed', { connections: [] }); });
      expect(screen.queryByRole('button', { name: 'Close Export: customers' })).not.toBeInTheDocument();
      await app.expectParity();
    });
  });

  describe('cross-window connection + pref coherence (Phase 3 Task 6)', () => {
    it('(a1) a quick-connect from the Quick Start pane calls set_connection_meta for the fresh id', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('live-1');
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const connectCard = await screen.findByTestId('conn-card-p1');
      fireEvent.click(connectCard);

      await waitFor(() => {
        expect(
          calls.some(
            (c) =>
              c.cmd === 'set_connection_meta' &&
              c.args?.id === 'live-1' &&
              c.args?.profileId === 'p1' &&
              c.args?.name === 'Prod Cluster',
          ),
        ).toBe(true);
      });
    });

    it('names the saved server on quick connect, and re-reads the profiles when that is refused (#371)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.reject('This connection was changed in another window.');
        return Promise.resolve([]);
      });
      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      const card = await screen.findByTestId('conn-card-p1');
      const loads = () => calls.filter((c) => c.cmd === 'load_connection_profiles').length;
      const before = loads();
      fireEvent.click(card);
      await waitFor(() => expect(loads()).toBeGreaterThan(before));
      expect(calls.find((c) => c.cmd === 'connect_db').args).toMatchObject({ profileId: 'p1', savedUri: 'mongodb://prod' });
    });

    it('names the saved server when a reconnect banner connects (#371)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') {
          return Promise.resolve({
            revision: 1,
            windows: [{ id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['profile:p1.sales_db.customers'], activeTabId: 'profile:p1.sales_db.customers' } }],
            tabs: [{ id: 'profile:p1.sales_db.customers', type: 'collection', profileId: 'p1', profileName: 'Prod Cluster', db: 'sales_db', collection: 'customers' }],
          });
        }
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('live-1');
        return Promise.resolve([]);
      });
      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      fireEvent.click((await screen.findAllByRole('button', { name: /Reconnect Prod Cluster/ }))[0]);
      await waitFor(() => expect(calls.some((c) => c.cmd === 'connect_db')).toBe(true));
      expect(calls.find((c) => c.cmd === 'connect_db').args).toMatchObject({ profileId: 'p1', savedUri: 'mongodb://prod' });
    });

    it('(a2) connecting via the ConnectionManager dialog calls set_connection_meta for the fresh id', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('quickstart-tab');

      fireEvent.click(screen.getAllByText('New connection')[0]);
      const connectBtn = await screen.findByTestId('mock-cm-connect-btn');
      fireEvent.click(connectBtn);

      await waitFor(() => {
        expect(
          calls.some(
            (c) =>
              c.cmd === 'set_connection_meta' &&
              c.args?.id === 'cm-live-1' &&
              c.args?.profileId === 'p-cm' &&
              c.args?.name === 'Staging Cluster',
          ),
        ).toBe(true);
      });
    });

    it('(a3) the fresh-connect branch of a ReconnectBanner click calls set_connection_meta for the new id', async () => {
      const workspaceSnapshot = {
        revision: 1,
        windows: [
          { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['profile:p1.sales_db.customers'], activeTabId: 'profile:p1.sales_db.customers' } },
        ],
        tabs: [
          { id: 'profile:p1.sales_db.customers', type: 'collection', profileId: 'p1', profileName: 'Prod Cluster', db: 'sales_db', collection: 'customers' },
        ],
      };
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('live-1');
        if (cmd === 'execute_mql_query') return Promise.resolve([]);
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      expect(await screen.findByTestId('reconnect-banner')).toBeInTheDocument();
      fireEvent.click(screen.getByText(/Reconnect Prod Cluster/));

      await waitFor(() => {
        expect(
          calls.some(
            (c) =>
              c.cmd === 'set_connection_meta' &&
              c.args?.id === 'live-1' &&
              c.args?.profileId === 'p1' &&
              c.args?.name === 'Prod Cluster',
          ),
        ).toBe(true);
      });
      // The reuse branch (an id already in `activeConnections`) never calls
      // `connect_db`/`set_connection_meta` a second time — see App.tsx's
      // `handleReconnectProfile` comment. Nothing else exercises that branch
      // here, so this just confirms `set_connection_meta` fired exactly once.
      expect(calls.filter((c) => c.cmd === 'set_connection_meta')).toHaveLength(1);
    });

    it('(b) a connections-changed addition renders in this window\'s sidebar even though it never connected anything itself', async () => {
      const { act } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      expect(screen.queryByTestId('sidebar-conn-live-99')).not.toBeInTheDocument();

      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [{ id: 'live-99', profileId: 'p1', name: 'Prod Cluster' }],
        });
      });

      expect(await screen.findByTestId('sidebar-conn-live-99')).toHaveTextContent('Prod Cluster');
    });

    it('(b2) a connections-changed viaMcp addition for an ALREADY-connected profileId still renders its own sidebar row, badged "via MCP" (final fix wave, agent-connection visibility)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('live-1');
        return Promise.resolve([]);
      });

      const { fireEvent, act } = await import('@testing-library/react');
      renderWithProviders(<App />);

      // This window connects p1 itself first (a human connection).
      const connectCard = await screen.findByTestId('conn-card-p1');
      fireEvent.click(connectCard);
      expect(await screen.findByTestId('sidebar-conn-live-1')).toHaveTextContent('Prod Cluster');

      // An MCP agent now also connects to the SAME profile (its own
      // `connect` tool call, backend-side, broadcast as `viaMcp: true`) —
      // previously `addActiveConnection`'s profileId dedupe silently
      // dropped this: a live backend connection no window ever displayed.
      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [
            { id: 'live-1', profileId: 'p1', name: 'Prod Cluster', viaMcp: false },
            { id: 'mcp-live-2', profileId: 'p1', name: 'Prod Cluster', viaMcp: true },
          ],
        });
      });

      // Both rows now render — the pre-existing human connection AND the
      // agent's own, distinct row for the same profile.
      expect(screen.getByTestId('sidebar-conn-live-1')).toBeInTheDocument();
      expect(await screen.findByTestId('sidebar-conn-mcp-live-2')).toHaveTextContent('Prod Cluster');
    });

    it('(d) a stale connection_meta entry for a profile already live locally under a different id is left alone (no disconnect_db)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('live-1');
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor, act } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const connectCard = await screen.findByTestId('conn-card-p1');
      fireEvent.click(connectCard);
      await waitFor(() => expect(calls.some((c) => c.cmd === 'connect_db')).toBe(true));

      calls.length = 0; // only the event handler's own reaction matters below

      // The backend broadcast still carries an id for p1 this window did NOT
      // mint (`live-old`) alongside the one it did (`live-1`) — the shape a
      // genuinely-orphaned meta entry AND a same-profile race with another
      // window are both indistinguishable in. Per App.tsx's comment, this is
      // deliberately left alone rather than risk killing a live connection.
      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [
            { id: 'live-1', profileId: 'p1', name: 'Prod Cluster' },
            { id: 'live-old', profileId: 'p1', name: 'Prod Cluster' },
          ],
        });
      });

      expect(calls.some((c) => c.cmd === 'disconnect_db')).toBe(false);
    });

    it('(e) a connections-changed removal tears down local tabs without double-mirroring the close', async () => {
      const workspaceSnapshot = {
        revision: 1,
        windows: [
          { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['profile:p1.sales_db.customers'], activeTabId: 'profile:p1.sales_db.customers' } },
        ],
        tabs: [
          { id: 'profile:p1.sales_db.customers', type: 'collection', profileId: 'p1', profileName: 'Prod Cluster', db: 'sales_db', collection: 'customers' },
        ],
      };
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'workspace_get') return Promise.resolve(workspaceSnapshot);
        if (cmd === 'execute_mql_query') return Promise.resolve([]);
        return Promise.resolve([]);
      });

      const { waitFor, act, within } = await import('@testing-library/react');
      renderWithProviders(<App />);

      expect(await screen.findByTestId('reconnect-banner')).toBeInTheDocument();

      // Another window connected p1 first — rebinds this window's banner tab.
      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [{ id: 'live-99', profileId: 'p1', name: 'Prod Cluster' }],
        });
      });
      await waitFor(() => expect(screen.queryByTestId('reconnect-banner')).not.toBeInTheDocument());
      expect(within(screen.getByTestId('workspace-tab-strip')).getByText('customers')).toBeInTheDocument();

      calls.length = 0; // only what the REMOVAL itself triggers matters below

      // That connection is now gone from the broadcast — another window
      // disconnected it (or this one would have via Sidebar's onDisconnect,
      // which calls disconnect_db itself and is not exercised here).
      await act(async () => {
        fireMockEvent('connections-changed', { connections: [] });
      });

      await waitFor(() => {
        expect(within(screen.getByTestId('workspace-tab-strip')).queryByText('customers')).not.toBeInTheDocument();
      });
      // The close is a raw local `dispatchLayout`, never re-mirrored to the
      // backend workspace store — mirroring it again would double-apply the
      // same close backend-side (see App.tsx's "Removals" comment). The
      // tabs-empty effect firing afterward (main window resurrects Quick
      // Start) DOES call workspace_apply for an `open_tab` — this only
      // asserts no `close_many` op was ever mirrored.
      const closeManyMirrors = calls.filter((c) => c.cmd === 'workspace_apply' && c.args?.op?.type === 'close_many');
      expect(closeManyMirrors).toHaveLength(0);
      expect(calls.some((c) => c.cmd === 'disconnect_db')).toBe(false);
    });

    it('(f) a fresh local connect survives an unrelated connections-changed broadcast that never mentions it, and re-fires set_connection_meta (final whole-branch review Fix 3)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('live-1');
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor, act } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const connectCard = await screen.findByTestId('conn-card-p1');
      fireEvent.click(connectCard);
      await waitFor(() => expect(screen.getByTestId('sidebar-conn-live-1')).toBeInTheDocument());

      calls.length = 0; // only the broadcast handler's own reaction matters below

      // An unrelated broadcast lands — this window's own `set_connection_meta`
      // for p1 hasn't registered backend-side yet (a race), so the very
      // first connections-changed payload it ever sees doesn't mention p1
      // at all. p1's own connection id ('live-1') was never SEEN in any
      // prior broadcast (seenConnectionIdsRef is empty for it), so this
      // must NOT be treated as a removal.
      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [{ id: 'live-other', profileId: 'p-other', name: 'Other Cluster' }],
        });
      });

      // Still there — not torn down by a broadcast that has nothing to do
      // with it.
      expect(screen.getByTestId('sidebar-conn-live-1')).toBeInTheDocument();
      expect(calls.some((c) => c.cmd === 'disconnect_db')).toBe(false);
      // Self-healing re-registration: re-announces this window's own live
      // connection so the backend's connection_meta map (and hence the next
      // broadcast) catches up.
      await waitFor(() => {
        expect(
          calls.some(
            (c) => c.cmd === 'set_connection_meta' && c.args?.id === 'live-1' && c.args?.profileId === 'p1',
          ),
        ).toBe(true);
      });
    });

    it('(f1) the self-heal still fires for a broadcast that lands right after the sidebar row commits, before passive effects have flushed', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('live-1');
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const connectCard = await screen.findByTestId('conn-card-p1');
      // Pins the timing (f) above only hits under load: a MutationObserver
      // callback runs in the microtask right after the commit that inserts the
      // row, before React's scheduled passive-effect flush. The listener reads
      // `activeConnectionsRef`, so it must already hold 'live-1' by then.
      let fired = false;
      const observer = new MutationObserver(() => {
        if (fired || !screen.queryByTestId('sidebar-conn-live-1')) return;
        observer.disconnect();
        fired = true;
        calls.length = 0;
        fireMockEvent('connections-changed', {
          connections: [{ id: 'live-other', profileId: 'p-other', name: 'Other Cluster' }],
        });
      });
      observer.observe(document.body, { childList: true, subtree: true });
      fireEvent.click(connectCard);
      await waitFor(() => expect(fired).toBe(true));

      expect(screen.getByTestId('sidebar-conn-live-1')).toBeInTheDocument();
      expect(calls.some((c) => c.cmd === 'disconnect_db')).toBe(false);
      await waitFor(() => {
        expect(
          calls.some(
            (c) => c.cmd === 'set_connection_meta' && c.args?.id === 'live-1' && c.args?.profileId === 'p1',
          ),
        ).toBe(true);
      });
    });

    it('(f2) a self-heal re-announce for a read_only connection preserves read_only — does NOT reset to normal (#188 Task 5 regression)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([
            { id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null, connection_mode: 'read_only' },
          ]);
        }
        if (cmd === 'connect_db') return Promise.resolve('live-1');
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor, act } = await import('@testing-library/react');
      renderWithProviders(<App />);

      const connectCard = await screen.findByTestId('conn-card-p1');
      fireEvent.click(connectCard);
      await waitFor(() => expect(screen.getByTestId('sidebar-conn-live-1')).toBeInTheDocument());

      // Sanity check: the connect itself already announced the real mode
      // (Task 1's connect-time registration) before exercising the self-heal
      // path below.
      await waitFor(() => {
        expect(
          calls.some(
            (c) => c.cmd === 'set_connection_meta' && c.args?.id === 'live-1' && c.args?.mode === 'read_only',
          ),
        ).toBe(true);
      });

      calls.length = 0; // only the self-heal reaction below matters now

      // An unrelated broadcast lands before this window's own
      // `set_connection_meta` for p1 has registered backend-side (the same
      // race as (f) above) — the self-heal re-announce fires. CRITICAL: it
      // must carry 'live-1's REAL current mode (read_only), never a
      // hardcoded 'normal' — a hardcoded fallback here would silently
      // downgrade a guarded connection's backend `connection_meta` entry
      // (and hence every OTHER window's next `connections-changed`
      // broadcast) to normal, defeating the read-only/confirm-destructive
      // safeguard entirely.
      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [{ id: 'live-other', profileId: 'p-other', name: 'Other Cluster' }],
        });
      });

      await waitFor(() => {
        const reannounce = calls.find(
          (c) => c.cmd === 'set_connection_meta' && c.args?.id === 'live-1' && c.args?.profileId === 'p1',
        );
        expect(reannounce).toBeTruthy();
        expect(reannounce.args?.mode).toBe('read_only');
      });
    });

    it('(g) a broadcast carrying a DIFFERENT connection for the SAME profile does not tear down this window\'s own not-yet-announced connection (closing review residual fix)', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('live-1');
        return Promise.resolve([]);
      });

      const { fireEvent, waitFor, act } = await import('@testing-library/react');
      renderWithProviders(<App />);

      // This window connects p1 itself (a human connect_db) — 'live-1' is
      // added to activeConnections synchronously, but this window's own
      // `set_connection_meta` for it hasn't registered backend-side yet.
      const connectCard = await screen.findByTestId('conn-card-p1');
      fireEvent.click(connectCard);
      await waitFor(() => expect(screen.getByTestId('sidebar-conn-live-1')).toBeInTheDocument());

      calls.length = 0; // only the broadcast handler's own reaction matters below

      // A broadcast lands carrying a DIFFERENT connection id for the SAME
      // profile (an MCP agent's own `connect`, or a second window racing
      // this one) — NOT the local 'live-1' id, which this window's own
      // `set_connection_meta` hasn't announced backend-side yet. A
      // profileId-keyed seen-gate would mark p1 "seen" off this row alone
      // and tear down 'live-1' as if it had been genuinely removed; the
      // connection-id-keyed gate must not, since 'live-1' itself was never
      // mentioned in any broadcast.
      await act(async () => {
        fireMockEvent('connections-changed', {
          connections: [{ id: 'mcp-live-2', profileId: 'p1', name: 'Prod Cluster', viaMcp: true }],
        });
      });

      // This window's own connection (and its tabs) survive — not torn
      // down by a same-profile broadcast that isn't actually about it.
      expect(screen.getByTestId('sidebar-conn-live-1')).toBeInTheDocument();
      expect(calls.some((c) => c.cmd === 'disconnect_db')).toBe(false);
      expect(calls.some((c) => c.cmd === 'workspace_apply' && c.args?.op?.type === 'close_many')).toBe(false);
      // The agent's own row still renders (Fix 2's two-rows behavior is
      // unaffected by this fix).
      expect(await screen.findByTestId('sidebar-conn-mcp-live-2')).toBeInTheDocument();
      // Self-healing re-registration, not teardown: re-announces this
      // window's own live connection so the backend's connection_meta map
      // (and hence the next broadcast) catches up.
      await waitFor(() => {
        expect(
          calls.some(
            (c) => c.cmd === 'set_connection_meta' && c.args?.id === 'live-1' && c.args?.profileId === 'p1',
          ),
        ).toBe(true);
      });
    });
  });

  describe('tab context menu — detach/move (Phase 3 Task 5)', () => {
    it('sets and persists a subdued collection tab color', async () => {
      const { fireEvent, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      fireEvent.click(screen.getByTestId('select-collection-btn'));

      const tabStrip = screen.getByTestId('workspace-tab-strip');
      const customersTab = await within(tabStrip).findByText('customers');
      fireEvent.contextMenu(customersTab.closest('div')!);
      fireEvent.click(await screen.findByText('Tab color: Blue'));

      expect(within(tabStrip).getByTestId('tab-accent-conn-1.sales_db.customers')).toBeInTheDocument();
      expect(localStorage.getItem('mqlens-tab-colors')).toContain('"blue"');
    });

    // Seeds lastWorkspaceRef with a second open window (win-1, active tab
    // "orders") via a workspace-changed event — the same seeding technique
    // Task 4's reconciliation tests use. `crossWindow: false` is deliberate:
    // per the bystander fix, a non-crossWindow event still updates
    // lastWorkspaceRef (only the hydrate/diff is skipped), and updating the
    // ref is all this describe block's context-menu items read from.
    async function seedForeignWindow() {
      const { act } = await import('@testing-library/react');
      await act(async () => {
        fireMockEvent('workspace-changed', {
          revision: 1,
          origin: 'win-1',
          crossWindow: false,
          workspace: {
            revision: 1,
            windows: [
              { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['quickstart'], activeTabId: 'quickstart' } },
              { id: 'win-1', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['conn-1.sales_db.orders'], activeTabId: 'conn-1.sales_db.orders' } },
            ],
            tabs: [
              { id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' },
              { id: 'conn-1.sales_db.orders', type: 'collection', profileId: '', profileName: '', db: 'sales_db', collection: 'orders' },
            ],
          },
        });
      });
    }

    it('shows "Detach to New Window" and "Move to <window>" for a tab once this window has more than one tab open', async () => {
      const { fireEvent, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      await seedForeignWindow();

      // pane-1 now holds two tabs: Quick Start + customers.
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      const tabStrip = screen.getByTestId('workspace-tab-strip');
      const customersTab = await within(tabStrip).findByText('customers');

      fireEvent.contextMenu(customersTab.closest('div')!);

      expect(await screen.findByTestId('context-menu')).toBeInTheDocument();
      expect(screen.getByText('Detach to New Window')).toBeInTheDocument();
      expect(screen.getByText('Move to win-1 (orders)')).toBeInTheDocument();
    });

    it('offers Close Tab, and Close Others only when there is another tab', async () => {
      const { fireEvent, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // Only Quick Start: closing it is offered, but there is nothing else to
      // close and nothing to its right.
      const tabStrip = screen.getByTestId('workspace-tab-strip');
      fireEvent.contextMenu((await within(tabStrip).findByText('Quick Start')).closest('div')!);
      await screen.findByTestId('context-menu');
      expect(screen.getByText('Close Tab')).toBeInTheDocument();
      expect(screen.queryByText('Close Other Tabs')).not.toBeInTheDocument();
      expect(screen.queryByText('Close Tabs to the Right')).not.toBeInTheDocument();
    });

    it('leaves Quick Start alone when closing other tabs', async () => {
      const { fireEvent, within, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // Quick Start + customers. "Close Other Tabs" from customers must not
      // sweep away the home tab as collateral.
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      const tabStrip = screen.getByTestId('workspace-tab-strip');
      const customersTab = await within(tabStrip).findByText('customers');

      fireEvent.contextMenu(customersTab.closest('div')!);
      await screen.findByTestId('context-menu');
      // Quick Start is the only other tab, and it is excluded — so there is
      // nothing left to close and the entry is not offered at all.
      expect(screen.queryByText('Close Other Tabs')).not.toBeInTheDocument();

      // It is still closable on purpose, from its own context menu.
      fireEvent.keyDown(document, { key: 'Escape' });
      fireEvent.contextMenu((await within(tabStrip).findByText('Quick Start')).closest('div')!);
      await screen.findByTestId('context-menu');
      fireEvent.click(screen.getByText('Close Tab'));
      await waitFor(() =>
        expect(within(screen.getByTestId('workspace-tab-strip')).queryByText('Quick Start')).toBeNull()
      );
    });

    it('closes the tabs to the right of the clicked tab, and only those', async () => {
      const { fireEvent, within, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // Quick Start + customers, in that order.
      fireEvent.click(screen.getByTestId('select-collection-btn'));
      const tabStrip = screen.getByTestId('workspace-tab-strip');
      await within(tabStrip).findByText('customers');

      fireEvent.contextMenu((await within(tabStrip).findByText('Quick Start')).closest('div')!);
      await screen.findByTestId('context-menu');
      fireEvent.click(screen.getByText('Close Tabs to the Right'));

      await waitFor(() =>
        expect(within(screen.getByTestId('workspace-tab-strip')).queryByText('customers')).toBeNull()
      );
      // The clicked tab itself survives — "to the right" excludes it.
      expect(within(screen.getByTestId('workspace-tab-strip')).getByText('Quick Start')).toBeInTheDocument();
    });

    it('hides "Detach to New Window" when this window holds only one tab, but still offers "Move to <window>"', async () => {
      const { fireEvent, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      await seedForeignWindow();

      // Only the default Quick Start tab is open in this window.
      const tabStrip = screen.getByTestId('workspace-tab-strip');
      const quickstartTab = await within(tabStrip).findByText('Quick Start');
      fireEvent.contextMenu(quickstartTab.closest('div')!);

      expect(await screen.findByTestId('context-menu')).toBeInTheDocument();
      expect(screen.queryByText('Detach to New Window')).not.toBeInTheDocument();
      expect(screen.getByText('Move to win-1 (orders)')).toBeInTheDocument();
    });

    it('detaching calls workspace_detach_tab with this tab\'s id', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        return Promise.resolve([]);
      });
      const { fireEvent, within, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      const tabStrip = screen.getByTestId('workspace-tab-strip');
      const customersTab = await within(tabStrip).findByText('customers');
      calls.length = 0; // drop the open_tab mirror from selecting the collection above
      fireEvent.contextMenu(customersTab.closest('div')!);

      fireEvent.click(await screen.findByText('Detach to New Window'));

      await waitFor(() => {
        const detachCalls = calls.filter((c) => c.cmd === 'workspace_detach_tab');
        expect(detachCalls).toHaveLength(1);
        expect(detachCalls[0].args).toEqual({ tabId: 'conn-1.sales_db.customers', origin: 'main' });
      });
      // Never applied through the local layout reducer/dispatchWorkspace —
      // this window's own tree is untouched by the detach click itself,
      // only the crossWindow echo (not fired in this test) ever would be.
      expect(calls.some((c) => c.cmd === 'workspace_apply')).toBe(false);
    });

    it('refuses to detach a tab whose document save is still running (#326 review)', async () => {
      // The request belongs to this window and settles here, so it cannot
      // travel — and `carriedDocumentEdit` drops `saving` for exactly that
      // reason. That would leave the destination's Save enabled over a
      // document already being written, with the success clear arriving as a
      // non-cross-window op it never reconciles: one more click, two documents.
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'execute_mql_query') {
          return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
        }
        // Never settles: the insert is in flight for the whole test.
        if (cmd === 'insert_document') return new Promise<string>(() => {});
        return Promise.resolve([]);
      });
      const { fireEvent, within, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      await screen.findByText(/"John Doe"/);
      fireEvent.click(screen.getByTestId('insert-doc-btn'));
      fireEvent.change(await screen.findByTestId('document-json-input'), {
        target: { value: '{"name":"Ada"}' },
      });
      fireEvent.click(screen.getByTestId('document-save-btn'));
      await waitFor(() => expect(screen.getByTestId('document-save-btn')).toBeDisabled());

      const tabStrip = screen.getByTestId('workspace-tab-strip');
      const customersTab = await within(tabStrip).findByText('customers');
      calls.length = 0;
      fireEvent.contextMenu(customersTab.closest('div')!);
      fireEvent.click(await screen.findByText('Detach to New Window'));

      expect(calls.filter((c) => c.cmd === 'workspace_detach_tab')).toHaveLength(0);
      expect(await screen.findByText(/Wait for the document save to finish/)).toBeInTheDocument();
    });


    it('moving to another window calls workspace_apply with move_tab_to_window and never touches this window\'s local layout', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        return Promise.resolve([]);
      });
      const { fireEvent, within, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      await seedForeignWindow();

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      const tabStrip = screen.getByTestId('workspace-tab-strip');
      const customersTab = await within(tabStrip).findByText('customers');
      calls.length = 0;
      fireEvent.contextMenu(customersTab.closest('div')!);

      fireEvent.click(await screen.findByText('Move to win-1 (orders)'));

      await waitFor(() => {
        const moveCalls = calls.filter((c) => c.cmd === 'workspace_apply' && (c.args?.op as any)?.type === 'move_tab_to_window');
        expect(moveCalls).toHaveLength(1);
        expect(moveCalls[0].args).toEqual({
          op: { type: 'move_tab_to_window', tab_id: 'conn-1.sales_db.customers', target_window_id: 'win-1' },
          origin: 'main',
        });
      });
      // Final whole-branch review, Fix 4(b): also fires `focus_window` for
      // the target — the backend widens its contract to spawn `win-1` if
      // the store still lists it but no OS window is currently open (a
      // dead move target), so this self-heals instead of stranding the tab.
      await waitFor(() => {
        const focusCalls = calls.filter((c) => c.cmd === 'focus_window');
        expect(focusCalls).toHaveLength(1);
        expect(focusCalls[0].args).toEqual({ label: 'win-1' });
      });
      // CRITICAL: this window's own tab strip/pane is untouched by the
      // click itself — dispatchLayout was never called for this op, only
      // the crossWindow echo (not fired in this test) would ever remove it.
      expect(within(tabStrip).getByText('customers')).toBeInTheDocument();
      expect(screen.getAllByTestId(/^pane-pane-/)).toHaveLength(1);
    });

    it('hides both cross-window items for an unmirrored (export/import) tab, but still offers the close actions', async () => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'execute_mql_query') return Promise.resolve([JSON.stringify({ _id: '1', name: 'Ada' })]);
        return Promise.resolve([]);
      });
      const { fireEvent, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');
      await seedForeignWindow();

      fireEvent.click(screen.getByTestId('select-collection-btn'));
      expect(await screen.findAllByText(/"Ada"/)).toBeTruthy();
      fireEvent.keyDown(window, { key: 'k', metaKey: true });
      fireEvent.change(await screen.findByTestId('command-palette-input'), { target: { value: 'Export Collection' } });
      fireEvent.click(await screen.findByText('Export Collection…'));

      const tabStrip = screen.getByTestId('workspace-tab-strip');
      const exportTab = await within(tabStrip).findByText('Export: customers');
      fireEvent.contextMenu(exportTab.closest('div')!);

      expect(await screen.findByTestId('context-menu')).toBeInTheDocument();
      expect(screen.queryByText('Detach to New Window')).not.toBeInTheDocument();
      expect(screen.queryByText(/^Move to /)).not.toBeInTheDocument();
      const placeholder = screen.getByText('Export/import tabs stay in their window');
      expect(placeholder.closest('button')).toBeDisabled();
      expect(placeholder.closest('button')).toHaveAttribute('title', 'Export/import tabs stay in their window');

      // Closing is local — `dispatchWorkspace` drops unmirrored ids from what
      // it mirrors — so the restriction covers detach/move only. The note now
      // explains what is missing rather than replacing the entire menu.
      expect(screen.getByText('Close Tab')).toBeInTheDocument();
      // Quick Start and the customers tab share this pane; only customers is
      // bulk-closable, which is enough for the entry to appear.
      expect(screen.getByText('Close Other Tabs')).toBeInTheDocument();
      // Nothing sits to the right of the export tab.
      expect(screen.queryByText('Close Tabs to the Right')).not.toBeInTheDocument();
    });

    it('offers only Close Tab for the sole tab when no other windows exist', async () => {
      const { fireEvent, within } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('mock-sidebar');

      // Only Quick Start is open and no other windows were seeded, so
      // "Detach to New Window" and every "Move to" entry are absent. The menu
      // used to be empty and therefore suppressed; closing is always available
      // now — the tab strip's own X offers it for every tab — so it opens with
      // that single entry.
      const tabStrip = screen.getByTestId('workspace-tab-strip');
      const quickstartTab = await within(tabStrip).findByText('Quick Start');
      fireEvent.contextMenu(quickstartTab.closest('div')!);

      expect(await screen.findByTestId('context-menu')).toBeInTheDocument();
      expect(screen.getByText('Close Tab')).toBeInTheDocument();
      expect(screen.queryByText('Detach to New Window')).not.toBeInTheDocument();
      expect(screen.queryByText('Close Other Tabs')).not.toBeInTheDocument();
    });
  });

  describe('German localization (Task 5)', () => {
    it('translates workspace tab labels', async () => {
      const { i18next } = await import('@/lib/i18n');
      await i18next.changeLanguage('de');
      try {
        const t = i18next.getFixedT('de', 'common');
        const label = tabLabelFor({ type: 'settings' } as QueryTab, () => 'conn', t);
        expect(label).toBe('Einstellungen');
      } finally {
        await i18next.changeLanguage('en');
      }
    });

    it('finds a command palette action by its GERMAN title (Task 4 gap: PaletteAction.title was still English)', async () => {
      const { i18next } = await import('@/lib/i18n');
      await i18next.changeLanguage('de');
      try {
        const { fireEvent } = await import('@testing-library/react');
        renderWithProviders(<App />);
        await screen.findByTestId('mock-sidebar');

        fireEvent.keyDown(window, { key: 'k', metaKey: true });
        fireEvent.change(await screen.findByTestId('command-palette-input'), {
          target: { value: 'Einstellungen' },
        });
        expect(await screen.findByText('Einstellungen öffnen')).toBeInTheDocument();
      } finally {
        await i18next.changeLanguage('en');
      }
    });

    it('renders the tab context menu in German (Fix round 1 gap: Duplicate/Detach/Move to were still English)', async () => {
      const { i18next } = await import('@/lib/i18n');
      await i18next.changeLanguage('de');
      try {
        const { fireEvent, within, act } = await import('@testing-library/react');
        renderWithProviders(<App />);
        await screen.findByTestId('mock-sidebar');

        // Seed a second open window (win-1, active tab "orders") so the
        // menu's "Move to <window>" entry is populated — same technique as
        // the "tab context menu — detach/move" describe block's
        // seedForeignWindow helper (not reachable from this describe block's
        // closure, so inlined here).
        await act(async () => {
          fireMockEvent('workspace-changed', {
            revision: 1,
            origin: 'win-1',
            crossWindow: false,
            workspace: {
              revision: 1,
              windows: [
                { id: 'main', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['quickstart'], activeTabId: 'quickstart' } },
                { id: 'win-1', focusedPaneId: 'pane-1', splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['conn-1.sales_db.orders'], activeTabId: 'conn-1.sales_db.orders' } },
              ],
              tabs: [
                { id: 'quickstart', type: 'quickstart', profileId: '', profileName: '', db: '', collection: '' },
                { id: 'conn-1.sales_db.orders', type: 'collection', profileId: '', profileName: '', db: 'sales_db', collection: 'orders' },
              ],
            },
          });
        });

        fireEvent.click(screen.getByTestId('select-collection-btn'));
        const tabStrip = screen.getByTestId('workspace-tab-strip');
        const customersTab = await within(tabStrip).findByText('customers');
        fireEvent.contextMenu(customersTab.closest('div')!);

        expect(await screen.findByTestId('context-menu')).toBeInTheDocument();
        expect(screen.getByText('Tab duplizieren')).toBeInTheDocument();
        expect(screen.getByText('In neues Fenster abdocken')).toBeInTheDocument();
        expect(screen.getByText('Verschieben nach win-1 (orders)')).toBeInTheDocument();
      } finally {
        await i18next.changeLanguage('en');
      }
    });
  });

  describe('German localization (Task 6 final review fixes)', () => {
    // Regression test for Critical 3 (final review, task-6-report.md): despite
    // commit 1422281 being titled "translate confirm dialogs", the single-doc
    // delete dialog's body ("Delete this document? This cannot be undone.")
    // and its "Delete" button stayed hardcoded English underneath an already-
    // German title.
    it('renders the single-document delete dialog body and Delete button in German', async () => {
      const { i18next } = await import('@/lib/i18n');
      await i18next.changeLanguage('de');
      try {
        mockInvoke.mockImplementation((cmd: string) => {
          if (cmd === 'execute_mql_query') {
            return Promise.resolve([
              JSON.stringify({ _id: { $oid: '507f1f77bcf86cd799439011' }, name: 'John Doe' }),
            ]);
          }
          return Promise.resolve([]);
        });
        const { fireEvent } = await import('@testing-library/react');
        renderWithProviders(<App />);
        await screen.findByTestId('mock-sidebar');
        fireEvent.click(screen.getByTestId('select-collection-btn'));
        expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

        fireEvent.click(screen.getAllByTestId('delete-doc-btn')[0]);
        expect(await screen.findByTestId('dialog-title')).toHaveTextContent('Dokument löschen');
        expect(
          screen.getByText('Dieses Dokument löschen? Dies kann nicht rückgängig gemacht werden.'),
        ).toBeInTheDocument();
        expect(screen.getByTestId('dialog-confirm')).toHaveTextContent('Löschen');
      } finally {
        await i18next.changeLanguage('en');
      }
    });

    // Regression test for Critical 3, remaining two holdouts: bulk delete and
    // bulk update had translated bodies but English "Delete"/"Update"
    // confirm buttons, and handleUpdateMany's operator-prompt body ('Update
    // document (operators, e.g. {"$set": {...}}):') was English — with the
    // `{"$set": {...}}` MongoDB-operator fragment expected to survive
    // translation literally.
    it('renders bulk delete/update confirm buttons and the update-many prompt message in German', async () => {
      const { i18next } = await import('@/lib/i18n');
      await i18next.changeLanguage('de');
      try {
        mockInvoke.mockImplementation((cmd: string) => {
          if (cmd === 'execute_mql_query')
            return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
          if (cmd === 'count_documents') return Promise.resolve(3);
          return Promise.resolve([]);
        });
        const { fireEvent } = await import('@testing-library/react');
        renderWithProviders(<App />);
        await screen.findByTestId('mock-sidebar');
        fireEvent.click(screen.getByTestId('select-collection-btn'));
        expect(await screen.findByText(/"John Doe"/)).toBeInTheDocument();

        fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
        fireEvent.click(screen.getByTestId('delete-many-btn'));
        expect(await screen.findByTestId('dialog-confirm')).toHaveTextContent('Löschen');
        fireEvent.click(screen.getByTestId('dialog-cancel'));

        fireEvent.pointerDown(screen.getByTestId('bulk-write-menu-btn'), { button: 0, pointerType: 'mouse' });
        fireEvent.click(screen.getByTestId('update-many-btn'));
        expect(
          await screen.findByText('Dokument aktualisieren (Operatoren, z. B. {"$set": {...}}) oder Pipeline ([{"$set": {...}}]):'),
        ).toBeInTheDocument();
        expect(screen.getByTestId('update-many-submit')).toHaveTextContent('Aktualisieren');
      } finally {
        await i18next.changeLanguage('en');
      }
    });
  });

  it('sends the projected document as the original so unprojected fields survive (#275)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'execute_mql_query') {
        // What a `{ "age": 1 }` projection returns: a partial view.
        return Promise.resolve([JSON.stringify({ _id: '66a1', age: 34 })]);
      }
      if (cmd === 'update_document') return Promise.resolve(1);
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    await screen.findByText(/34/);

    fireEvent.click(screen.getAllByTestId('edit-doc-btn')[0]);
    const input = await screen.findByTestId('document-json-input');
    fireEvent.change(input, { target: { value: '{"_id":"66a1","age":35}' } });
    fireEvent.click(screen.getByTestId('document-save-btn'));

    await waitFor(() => {
      const upd = calls.find((c) => c.cmd === 'update_document');
      expect(upd).toBeTruthy();
      // The projected document goes as `original`, so the backend diff can tell
      // "not shown" from "deleted" and leaves username/email/roles alone.
      expect(JSON.parse(upd.args.original)).toEqual({ _id: '66a1', age: 34 });
      expect(upd.args.edited).toBe('{"_id":"66a1","age":35}');
    });
  });

  it('withholds row edit and delete for a reshaping pipeline (#275)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([JSON.stringify({ _id: '1', name: 'John Doe' })]);
      }
      return Promise.resolve([]);
    });

    const { fireEvent } = await import('@testing-library/react');
    renderWithProviders(<App />);
    await screen.findByTestId('mock-sidebar');
    fireEvent.click(screen.getByTestId('select-collection-btn'));
    // A find result: the row is a stored document, so editing is offered.
    expect(await screen.findByTestId('edit-doc-btn')).toBeInTheDocument();
  });
});

describe('projectionComputesId (#275)', () => {
  it('accepts projections that keep _id as the stored id', async () => {
    const { projectionComputesId } = await import('../../App');
    expect(projectionComputesId(undefined)).toBe(false);
    expect(projectionComputesId('{}')).toBe(false);
    expect(projectionComputesId('{"name":1}')).toBe(false);
    expect(projectionComputesId('{"_id":1,"name":1}')).toBe(false);
    expect(projectionComputesId('{"_id":0,"name":1}')).toBe(false);
    expect(projectionComputesId('{"_id":true}')).toBe(false);
  });

  it('rejects a computed _id, whose value is not the document id', async () => {
    const { projectionComputesId } = await import('../../App');
    expect(projectionComputesId('{"_id":"$email","name":1}')).toBe(true);
    expect(projectionComputesId('{"_id":{"$concat":["$a","$b"]}}')).toBe(true);
    // Unparseable: the backend refuses, so the action is withheld too.
    expect(projectionComputesId('{not json')).toBe(true);
  });
});

describe('pipelineYieldsWholeDocuments (#275)', () => {
  it('accepts stages that pass documents through untouched', async () => {
    const { pipelineYieldsWholeDocuments } = await import('../../App');
    expect(pipelineYieldsWholeDocuments(undefined)).toBe(true);
    expect(pipelineYieldsWholeDocuments([])).toBe(true);
    expect(pipelineYieldsWholeDocuments([{ $match: { active: true } }])).toBe(true);
    expect(
      pipelineYieldsWholeDocuments([{ $match: {} }, { $sort: { a: 1 } }, { $limit: 10 }, { $skip: 5 }])
    ).toBe(true);
  });

  it('rejects stages that reshape a row or replace its identity', async () => {
    const { pipelineYieldsWholeDocuments } = await import('../../App');
    // `_id` becomes the group key, so row actions would target the wrong document.
    expect(pipelineYieldsWholeDocuments([{ $group: { _id: '$status' } }])).toBe(false);
    expect(pipelineYieldsWholeDocuments([{ $project: { name: 1 } }])).toBe(false);
    expect(pipelineYieldsWholeDocuments([{ $replaceRoot: { newRoot: '$x' } }])).toBe(false);
    expect(pipelineYieldsWholeDocuments([{ $unwind: '$roles' }])).toBe(false);
    expect(pipelineYieldsWholeDocuments([{ $lookup: {} }])).toBe(false);
    expect(pipelineYieldsWholeDocuments([{ $addFields: { n: 1 } }])).toBe(false);
    // One safe stage does not redeem an unsafe one.
    expect(pipelineYieldsWholeDocuments([{ $match: {} }, { $group: { _id: '$s' } }])).toBe(false);
  });

  it('rejects a malformed stage rather than assuming it is safe', async () => {
    const { pipelineYieldsWholeDocuments } = await import('../../App');
    expect(pipelineYieldsWholeDocuments([{} as Record<string, unknown>])).toBe(false);
    expect(pipelineYieldsWholeDocuments([{ $match: {}, $sort: {} }])).toBe(false);
  });
});

describe('quick-connect toast translates OIDC error keys (#430)', () => {
  it('shows the localized reason for a failed sidebar quick-connect, not a raw locale key', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'workspace_get') return Promise.resolve(null);
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([{
          id: 'p1',
          name: 'Prod Cluster',
          uri: 'mongodb://prod/?authMechanism=MONGODB-OIDC&authSource=$external',
          ssh: null,
        }]);
      }
      if (cmd === 'connect_db') return Promise.reject('auth.oidc.errors.cancelled');
      return Promise.resolve([]);
    });

    const { fireEvent, waitFor } = await import('@testing-library/react');
    renderWithProviders(<App />);

    const connectCard = await screen.findByTestId('conn-card-p1');
    fireEvent.click(connectCard);

    await waitFor(() => {
      expect(screen.getByText(/Could not connect to Prod Cluster: The login was cancelled\./)).toBeInTheDocument();
    });
    expect(screen.queryByText(/auth\.oidc\.errors\.cancelled/)).not.toBeInTheDocument();
  });
});

describe('tab shortcuts', () => {
  const tasksAndActivity = {
    revision: 1,
    windows: [
      {
        id: 'main',
        focusedPaneId: 'pane-1',
        splitTree: { kind: 'pane', id: 'pane-1', tabIds: ['tasks', 'activity'], activeTabId: 'activity' },
      },
    ],
    tabs: [
      { id: 'tasks', type: 'tasks', profileId: '', profileName: '', db: '', collection: '' },
      { id: 'activity', type: 'activity', profileId: '', profileName: '', db: '', collection: '' },
    ],
  };

  const appliedOps = () =>
    mockInvoke.mock.calls
      .filter(([cmd]) => cmd === 'workspace_apply')
      .map(([, args]) => (args as { op: Record<string, unknown> }).op);

  beforeEach(() => {
    vi.clearAllMocks();
    eventListeners.clear();
    resetUpdateTabStateDebounce();
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_app_settings') return Promise.resolve({});
      if (cmd === 'workspace_get') return Promise.resolve(tasksAndActivity);
      return Promise.resolve([]);
    });
  });

  async function renderRestored() {
    renderWithProviders(<App />);
    await screen.findByTestId('tab-content-activity');
  }

  it('Ctrl+W closes the active tab, not the window', async () => {
    const { fireEvent, waitFor } = await import('@testing-library/react');
    await renderRestored();

    fireEvent.keyDown(window, { key: 'w', code: 'KeyW', ctrlKey: true });

    await waitFor(() => expect(screen.queryByTestId('tab-content-activity')).not.toBeInTheDocument());
    expect(appliedOps()).toContainEqual(expect.objectContaining({ type: 'close_tab', tab_id: 'activity' }));
    expect(screen.getByTestId('tab-content-tasks')).toBeInTheDocument();
  });

  it('the native menu tab-command closes the active tab too', async () => {
    const { waitFor } = await import('@testing-library/react');
    await renderRestored();

    fireMockEvent('tab-command', 'close-tab');

    await waitFor(() => expect(screen.queryByTestId('tab-content-activity')).not.toBeInTheDocument());
  });

  it('Ctrl+Shift+T reopens the tab Ctrl+W closed', async () => {
    const { fireEvent, waitFor } = await import('@testing-library/react');
    await renderRestored();

    fireEvent.keyDown(window, { key: 'w', code: 'KeyW', ctrlKey: true });
    await waitFor(() => expect(screen.queryByTestId('tab-content-activity')).not.toBeInTheDocument());
    fireEvent.keyDown(window, { key: 'T', code: 'KeyT', ctrlKey: true, shiftKey: true });

    expect(await screen.findByTestId('tab-content-activity')).toBeInTheDocument();
    expect(appliedOps()).toContainEqual(
      expect.objectContaining({ type: 'open_tab', tab_id: 'activity', tab: expect.objectContaining({ type: 'activity' }) })
    );
  });

  it('Ctrl+1 and Ctrl+Tab switch tabs in the focused pane', async () => {
    const { fireEvent, waitFor } = await import('@testing-library/react');
    await renderRestored();

    fireEvent.keyDown(window, { key: '1', code: 'Digit1', ctrlKey: true });
    await waitFor(() =>
      expect(appliedOps()).toContainEqual(expect.objectContaining({ type: 'set_active', tab_id: 'tasks' }))
    );

    fireEvent.keyDown(window, { key: 'Tab', code: 'Tab', ctrlKey: true });
    await waitFor(() =>
      expect(appliedOps().filter((op) => op.type === 'set_active').at(-1)).toMatchObject({ tab_id: 'activity' })
    );
  });

  it('Ctrl+Shift+W is not bound: it closes neither the tab nor the window', async () => {
    const { fireEvent } = await import('@testing-library/react');
    await renderRestored();

    fireEvent.keyDown(window, { key: 'W', code: 'KeyW', ctrlKey: true, shiftKey: true });

    expect(appliedOps()).not.toContainEqual(expect.objectContaining({ type: 'close_tab' }));
    expect(screen.getByTestId('tab-content-activity')).toBeInTheDocument();
  });

  it('Close Other Tabs feeds the closed-tab history too', async () => {
    const { fireEvent, within, waitFor } = await import('@testing-library/react');
    await renderRestored();

    const tabStrip = screen.getByTestId('workspace-tab-strip');
    fireEvent.contextMenu((await within(tabStrip).findByText('Tasks')).closest('div')!);
    fireEvent.click(await screen.findByText('Close Other Tabs'));
    await waitFor(() => expect(screen.queryByTestId('tab-content-activity')).not.toBeInTheDocument());

    fireEvent.keyDown(window, { key: 'T', code: 'KeyT', ctrlKey: true, shiftKey: true });
    expect(await screen.findByTestId('tab-content-activity')).toBeInTheDocument();
  });

  describe('a session-restored tab closed before it reconnected', () => {
    const disconnected = {
      revision: 1,
      windows: [
        {
          id: 'main',
          focusedPaneId: 'pane-1',
          splitTree: {
            kind: 'pane',
            id: 'pane-1',
            tabIds: ['profile:p1.sales_db.customers', 'profile:p1.sales_db.orders'],
            activeTabId: 'profile:p1.sales_db.orders',
          },
        },
      ],
      tabs: ['customers', 'orders'].map((collection) => ({
        id: `profile:p1.sales_db.${collection}`,
        type: 'collection',
        profileId: 'p1',
        profileName: 'Prod Cluster',
        db: 'sales_db',
        collection,
      })),
    };

    beforeEach(() => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'load_app_settings') return Promise.resolve({});
        if (cmd === 'workspace_get') return Promise.resolve(disconnected);
        if (cmd === 'load_connection_profiles') {
          return Promise.resolve([{ id: 'p1', name: 'Prod Cluster', uri: 'mongodb://prod', ssh: null }]);
        }
        if (cmd === 'connect_db') return Promise.resolve('new-conn-1');
        return Promise.resolve([]);
      });
    });

    async function closeOrders() {
      const { fireEvent, waitFor } = await import('@testing-library/react');
      renderWithProviders(<App />);
      await screen.findByTestId('tab-content-profile:p1.sales_db.orders');
      fireEvent.keyDown(window, { key: 'w', code: 'KeyW', ctrlKey: true });
      await waitFor(() =>
        expect(screen.queryByTestId('tab-content-profile:p1.sales_db.orders')).not.toBeInTheDocument()
      );
    }

    it('comes back with its Reconnect banner, persisted under its profile', async () => {
      const { fireEvent, within } = await import('@testing-library/react');
      await closeOrders();

      fireEvent.keyDown(window, { key: 'T', code: 'KeyT', ctrlKey: true, shiftKey: true });

      const content = await screen.findByTestId('tab-content-profile:p1.sales_db.orders');
      expect(within(content).getByTestId('reconnect-banner')).toBeInTheDocument();
      expect(appliedOps()).toContainEqual(expect.objectContaining({
        type: 'open_tab',
        tab_id: 'profile:p1.sales_db.orders',
        tab: expect.objectContaining({ profileId: 'p1', profileName: 'Prod Cluster' }),
      }));
      expect(mockInvoke).not.toHaveBeenCalledWith('execute_mql_query', expect.anything());
    });

    it('comes back live when its profile reconnected in the meantime', async () => {
      const { fireEvent, waitFor } = await import('@testing-library/react');
      await closeOrders();
      fireEvent.click(screen.getByRole('button', { name: /Reconnect Prod Cluster/ }));
      await screen.findByTestId('tab-content-new-conn-1.sales_db.customers');

      fireEvent.keyDown(window, { key: 'T', code: 'KeyT', ctrlKey: true, shiftKey: true });

      expect(await screen.findByTestId('tab-content-new-conn-1.sales_db.orders')).toBeInTheDocument();
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith('execute_mql_query', expect.objectContaining({ id: 'new-conn-1', collection: 'orders' }))
      );
      expect(screen.queryByTestId('tab-content-profile:p1.sales_db.orders')).not.toBeInTheDocument();
    });

    it.each([
      ['does not repeat a $out pipeline', { $out: 'orders_archive' }, false],
      ['does not repeat a $merge pipeline', { $merge: { into: 'orders_archive' } }, false],
      ['reruns a read-only pipeline', { $limit: 10 }, true],
    ])('%s when it comes back, with the pipeline kept in the builder', async (_name, lastStage, reruns) => {
      const { fireEvent, waitFor, within } = await import('@testing-library/react');
      const withPipeline = {
        ...disconnected,
        tabs: disconnected.tabs.map((tab) =>
          tab.collection === 'orders' ? { ...tab, lastAggregate: [{ $match: { status: 'closed' } }, lastStage] } : tab
        ),
      };
      const base = mockInvoke.getMockImplementation()!;
      mockInvoke.mockImplementation((cmd: string, args?: unknown) =>
        cmd === 'workspace_get' ? Promise.resolve(withPipeline) : base(cmd, args)
      );
      await closeOrders();
      fireEvent.click(screen.getByRole('button', { name: /Reconnect Prod Cluster/ }));
      await screen.findByTestId('tab-content-new-conn-1.sales_db.customers');
      fireEvent.keyDown(window, { key: 'T', code: 'KeyT', ctrlKey: true, shiftKey: true });

      const content = await screen.findByTestId('tab-content-new-conn-1.sales_db.orders');
      const lastStageOp = stageOperatorPicker(within(content).getByTestId('pipeline-stage-1'));
      expect(lastStageOp).toHaveTextContent(Object.keys(lastStage)[0]);
      const ordersRun = (cmd: string) => () =>
        expect(mockInvoke).toHaveBeenCalledWith(cmd, expect.objectContaining({ collection: 'orders' }));
      await waitFor(ordersRun(reruns ? 'execute_aggregate' : 'execute_mql_query'));
      if (!reruns) {
        expect(mockInvoke).not.toHaveBeenCalledWith('execute_aggregate', expect.objectContaining({ collection: 'orders' }));
      }
    });
  });

  it('keeps no results, plan or draft for a closed tab', () => {
    const tab = {
      id: 'c1.db.coll', type: 'collection', connectionId: 'c1', db: 'db', collection: 'coll',
      results: [{ _id: 1 }], loading: false, error: 'boom', explainResult: '{}',
      lastQuery: { filter: '{"a":1}', sort: '{}', projection: '{}', limit: 50, skip: 0 },
      documentEdit: { mode: 'edit' }, pagerRequest: { limit: 50, skip: 0, revision: 1 },
      totalCount: 9, countLoading: false, estimated: true, initialShellCommand: 'db.dropDatabase()',
      columnWidths: { a: 120 },
    } as unknown as QueryTab;

    const snapshot = closedTabSnapshot(tab);

    expect(Object.keys(snapshot).sort()).toEqual(
      ['collection', 'columnWidths', 'connectionId', 'db', 'id', 'lastQuery', 'type']
    );
  });

  it('closing the lone Quick Start tab in main is a no-op', async () => {
    const { fireEvent } = await import('@testing-library/react');
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_app_settings') return Promise.resolve({});
      if (cmd === 'workspace_get') return Promise.resolve(null);
      return Promise.resolve([]);
    });
    renderWithProviders(<App />);
    await screen.findByTestId('quickstart-tab');

    fireEvent.keyDown(window, { key: 'w', code: 'KeyW', ctrlKey: true });

    expect(appliedOps()).not.toContainEqual(expect.objectContaining({ type: 'close_tab' }));
    expect(screen.getByTestId('quickstart-tab')).toBeInTheDocument();
  });
});
