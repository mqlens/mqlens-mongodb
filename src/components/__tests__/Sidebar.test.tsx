import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { ReactElement } from 'react';
import { render as rtlRender, screen, fireEvent, waitFor } from '@testing-library/react';
import { Sidebar } from '../Sidebar';
import { DialogProvider } from '../dialogs/DialogProvider';

vi.mock('../theme/ThemePicker', () => ({
  ThemePicker: () => <div data-testid="theme-picker">Theme presets</div>,
}));

// Sidebar now uses the in-app dialog system, so it must render inside a provider.
const render = (ui: ReactElement) => rtlRender(<DialogProvider>{ui}</DialogProvider>);

const openManageMenu = async () => {
  const trigger = await screen.findByRole('menuitem', { name: 'Manage' });
  fireEvent.keyDown(trigger, { key: 'ArrowRight' });
  return trigger;
};

// Mock Tauri invoke function
const mockInvoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: any[]) => mockInvoke(...args),
}));

describe('Sidebar Component', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'list_all_saved_queries') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
  });

  it('renders connect button initially when no connections are active', () => {
    const handleOpenModal = vi.fn();
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[]}
        onOpenConnectionManager={handleOpenModal}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );
    
    const connectBtn = screen.getByRole('button', { name: /connect to database/i });
    expect(connectBtn).toBeInTheDocument();
    
    fireEvent.click(connectBtn);
    expect(handleOpenModal).toHaveBeenCalledTimes(1);
  });

  it('badges a connection opened via MCP with "via MCP", and not a human-opened one', () => {
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[
          { id: 'conn-1', name: 'Agent Conn', uri: 'mongodb://mock1', viaMcp: true },
          { id: 'conn-2', name: 'Human Conn', uri: 'mongodb://mock2', viaMcp: false },
        ]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    const badges = screen.getAllByTestId('connection-via-mcp-badge');
    expect(badges).toHaveLength(1);
    expect(screen.getByText('Agent Conn')).toBeInTheDocument();
    expect(screen.getByText('Human Conn')).toBeInTheDocument();
  });

  it('badges a read_only connection "read-only" and a confirm_destructive connection "guarded", but not a normal one (#188 Task 5)', () => {
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[
          { id: 'conn-1', name: 'Prod Cluster', uri: 'mongodb://mock1', mode: 'read_only' },
          { id: 'conn-2', name: 'Guarded Cluster', uri: 'mongodb://mock2', mode: 'confirm_destructive' },
          { id: 'conn-3', name: 'Normal Cluster', uri: 'mongodb://mock3', mode: 'normal' },
        ]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    const badges = screen.getAllByTestId('connection-mode-badge');
    expect(badges).toHaveLength(2);

    const readOnlyBadge = badges.find((b) => b.getAttribute('data-mode') === 'read_only');
    expect(readOnlyBadge).toHaveTextContent('read-only');

    const guardedBadge = badges.find((b) => b.getAttribute('data-mode') === 'confirm_destructive');
    expect(guardedBadge).toHaveTextContent('guarded');

    expect(screen.getByText('Normal Cluster')).toBeInTheDocument();
  });

  it('filters the tree by the search box (database names)', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases') {
        if (args.id === 'conn-1') return Promise.resolve(['sales_db', 'user_analytics']);
      }
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB 1', uri: 'mongodb://mock1' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    // Both databases visible before filtering.
    expect(await screen.findByText('sales_db')).toBeInTheDocument();
    expect(await screen.findByText('user_analytics')).toBeInTheDocument();

    // Typing "sales" hides the non-matching database.
    fireEvent.change(screen.getByTestId('sidebar-search'), { target: { value: 'sales' } });
    expect(screen.getByText('sales_db')).toBeInTheDocument();
    expect(screen.queryByText('user_analytics')).toBeNull();

    // Clearing restores everything.
    fireEvent.click(screen.getByRole('button', { name: /clear search/i }));
    expect(screen.getByText('user_analytics')).toBeInTheDocument();
  });

  it.each([
    ['Ctrl', { ctrlKey: true }],
    ['Command', { metaKey: true }],
  ])('focuses sidebar search with %s+F', async (_label, modifier) => {
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    const search = screen.getByTestId('sidebar-search');
    const event = new KeyboardEvent('keydown', {
      key: 'f',
      ...modifier,
      bubbles: true,
      cancelable: true,
    });

    window.dispatchEvent(event);

    expect(search).toHaveFocus();
    expect(event.defaultPrevented).toBe(true);
  });

  it('does not steal Ctrl+F from Monaco editors', () => {
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    const monaco = document.createElement('div');
    monaco.className = 'monaco-editor';
    const textarea = document.createElement('textarea');
    monaco.appendChild(textarea);
    document.body.appendChild(monaco);
    textarea.focus();

    const event = new KeyboardEvent('keydown', {
      key: 'f',
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    });
    textarea.dispatchEvent(event);

    expect(textarea).toHaveFocus();
    expect(screen.getByTestId('sidebar-search')).not.toHaveFocus();
    expect(event.defaultPrevented).toBe(false);

    monaco.remove();
  });

  it('handles rendering multiple connections, databases, collections, and indexes', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases') {
        if (args.id === 'conn-1') {
          return Promise.resolve(['sales_db']);
        }
        if (args.id === 'conn-2') {
          return Promise.resolve(['user_analytics']);
        }
      }
      if (cmd === 'list_collections') {
        if (args.id === 'conn-1' && args.db === 'sales_db') {
          return Promise.resolve([{ name: 'customers', type: 'collection' }]);
        }
      }
      if (cmd === 'list_indexes') {
        if (args.id === 'conn-1' && args.db === 'sales_db' && args.collection === 'customers') {
          return Promise.resolve([
            { name: '_id_', keys: '{"_id":1}', unique: true, sparse: false },
            { name: 'email_1', keys: '{"email":1}', unique: false, sparse: false },
          ]);
        }
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const activeConnections = [
      { id: 'conn-1', name: 'Mock DB 1', uri: 'mongodb://mock1' },
      { id: 'conn-2', name: 'Mock DB 2', uri: 'mongodb://mock2' },
    ];

    const handleSelectCollection = vi.fn();
    const handleDisconnect = vi.fn();

    const handleSelectIndex = vi.fn();
    const handleDeleteIndex = vi.fn();

    render(
      <Sidebar
        onSelectCollection={handleSelectCollection}
        onSelectIndex={handleSelectIndex}
        onDeleteIndex={handleDeleteIndex}
        activeCollection={null}
        activeConnections={activeConnections}
        onOpenConnectionManager={() => {}}
        onDisconnect={handleDisconnect}
        onOpenSettings={() => {}}
      />
    );

    // Verify both connection names are rendered
    const conn1Node = await screen.findByText('Mock DB 1');
    const conn2Node = await screen.findByText('Mock DB 2');
    expect(conn1Node).toBeInTheDocument();
    expect(conn2Node).toBeInTheDocument();

    // Verify databases are fetched automatically and connection is expanded
    const dbNode = await screen.findByText('sales_db');
    const db2Node = await screen.findByText('user_analytics');
    expect(dbNode).toBeInTheDocument();
    expect(db2Node).toBeInTheDocument();

    // Click database "sales_db" to expand it and reveal "collections" virtual folder
    fireEvent.click(dbNode);

    // Wait for "collections" virtual folder to appear
    const collectionsFolder = await screen.findByText('Collections');
    expect(collectionsFolder).toBeInTheDocument();

    // Expand "collections" virtual folder
    fireEvent.click(collectionsFolder);

    // Wait for collection "customers" to appear
    const collectionNode = await screen.findByText('customers');
    expect(collectionNode).toBeInTheDocument();

    // Click on collection to trigger select and expand indexes
    fireEvent.click(collectionNode);

    expect(handleSelectCollection).toHaveBeenCalledWith('conn-1', 'sales_db', 'customers');

    // Find and expand "indexes" virtual folder
    const indexesFolder = await screen.findByText('indexes');
    expect(indexesFolder).toBeInTheDocument();
    fireEvent.click(indexesFolder);

    // Wait for indexes to appear
    await waitFor(() => {
      expect(screen.getByText('email_1')).toBeInTheDocument();
      expect(screen.getByText('_id_')).toBeInTheDocument();
    });

    // Test clicking an index node triggers onSelectIndex
    const indexNode = screen.getByText('email_1');
    fireEvent.click(indexNode);
    expect(handleSelectIndex).toHaveBeenCalledWith('conn-1', 'sales_db', 'customers', 'email_1');

    // Irreversible index deletion is nested, while the safe copy action stays
    // directly available from the first menu level.
    fireEvent.contextMenu(indexNode);
    expect(screen.getByText('Copy Index Name')).toBeInTheDocument();
    expect(screen.queryByText('Delete Index')).toBeNull();
    await openManageMenu();
    fireEvent.click(await screen.findByText('Delete Index'));
    expect(handleDeleteIndex).toHaveBeenCalledWith('conn-1', 'sales_db', 'customers', 'email_1');

    // Test disconnect click
    const disconnectBtns = screen.getAllByRole('button', { name: /disconnect/i });
    fireEvent.click(disconnectBtns[0]);
    expect(handleDisconnect).toHaveBeenCalledWith('conn-1');
  });

  it('renders a distinct icon for time-series collections (#137)', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections' && args.db === 'sales_db') {
        return Promise.resolve([
          { name: 'customers', type: 'collection' },
          { name: 'sensor_readings', type: 'timeseries' },
          { name: 'active_users', type: 'view' },
        ]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    fireEvent.click(await screen.findByText('sales_db'));
    fireEvent.click(await screen.findByText('Collections'));
    await screen.findByText('sensor_readings');
    expect(screen.getByText('customers')).toBeInTheDocument();

    // Views live in their own folder — expand it so the view row is actually
    // rendered; otherwise the "views unaffected" check below is vacuous.
    fireEvent.click(screen.getByText('Views'));
    await screen.findByText('active_users');

    // Exactly one row gets the time-series icon — the regular collection
    // (and anything else in the tree, including the view row) keeps the
    // generic Layers icon.
    const tsIcons = screen.getAllByTestId('coll-icon-timeseries');
    expect(tsIcons).toHaveLength(1);
    expect(tsIcons[0]).toHaveAttribute('aria-label', 'Time-series collection');
    expect(tsIcons[0].closest('div')).toHaveTextContent('sensor_readings');
  });

  it('shows a cluster-health popover when hovering a connection (#114)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([]);
      if (cmd === 'repl_set_status')
        return Promise.resolve({
          isReplicaSet: true, clusterType: 'replicaSet', set: 'rs0', myStateStr: 'PRIMARY', mongoVersion: '7.0.0',
          members: [
            { name: 'db1:27017', stateStr: 'PRIMARY', health: 1, self: true, uptimeSecs: 1, optimeDateMs: 1, pingMs: null, syncSource: '', lagSecs: null },
          ],
        });
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        clusterHoverDelayMs={0}
      />
    );
    const row = await screen.findByLabelText('Connection Mock DB');
    expect(mockInvoke).not.toHaveBeenCalledWith('repl_set_status', expect.anything());
    fireEvent.mouseEnter(row);
    expect(await screen.findByTestId('cluster-health-card')).toBeInTheDocument();
    expect(await screen.findByText('rs0')).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith('repl_set_status', { id: 'conn-1' });
    // #114 follow-up: connection name is passed through; the fixture's
    // auth-less uri ('mongodb://mock') means no user line.
    expect(screen.getByTestId('cluster-card-connection')).toHaveTextContent('Mock DB');
    expect(screen.queryByTestId('cluster-card-user')).toBeNull();
  });

  it('closes the cluster-health popover on Escape (#114)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([]);
      if (cmd === 'repl_set_status')
        return Promise.resolve({
          isReplicaSet: true, clusterType: 'replicaSet', set: 'rs0', myStateStr: 'PRIMARY', mongoVersion: '7.0.0',
          members: [
            { name: 'db1:27017', stateStr: 'PRIMARY', health: 1, self: true, uptimeSecs: 1, optimeDateMs: 1, pingMs: null, syncSource: '', lagSecs: null },
          ],
        });
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        clusterHoverDelayMs={0}
      />
    );
    const row = await screen.findByLabelText('Connection Mock DB');
    fireEvent.mouseEnter(row);
    expect(await screen.findByTestId('cluster-health-card')).toBeInTheDocument();

    fireEvent.keyDown(document, { key: 'Escape' });

    await waitFor(() => expect(screen.queryByTestId('cluster-health-card')).toBeNull());
  });

  it('refetches cluster health once per open when closed then reopened (#114)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([]);
      if (cmd === 'repl_set_status')
        return Promise.resolve({
          isReplicaSet: true, clusterType: 'replicaSet', set: 'rs0', myStateStr: 'PRIMARY', mongoVersion: '7.0.0',
          members: [
            { name: 'db1:27017', stateStr: 'PRIMARY', health: 1, self: true, uptimeSecs: 1, optimeDateMs: 1, pingMs: null, syncSource: '', lagSecs: null },
          ],
        });
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        clusterHoverDelayMs={0}
      />
    );
    const row = await screen.findByLabelText('Connection Mock DB');

    fireEvent.mouseEnter(row);
    expect(await screen.findByTestId('cluster-health-card')).toBeInTheDocument();

    fireEvent.mouseLeave(row);
    // Grace close is 150ms of real time before the popover actually closes.
    await waitFor(() => expect(screen.queryByTestId('cluster-health-card')).toBeNull());

    fireEvent.mouseEnter(row);
    expect(await screen.findByTestId('cluster-health-card')).toBeInTheDocument();

    const replSetStatusCalls = mockInvoke.mock.calls.filter(([cmd]) => cmd === 'repl_set_status');
    expect(replSetStatusCalls).toHaveLength(2);
  });

  it('shows a database stats popover when hovering a database row (#178)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([]);
      if (cmd === 'db_stats')
        return Promise.resolve({
          collections: 3, views: 0, objects: 100, avgObjSize: 128,
          dataSize: 12800, storageSize: 20000, indexes: 4, totalIndexSize: 4096,
        });
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        clusterHoverDelayMs={0}
      />
    );

    const dbRow = await screen.findByLabelText('Database sales_db');
    fireEvent.mouseEnter(dbRow);
    expect(await screen.findByTestId('db-stats-card')).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith('db_stats', { id: 'conn-1', db: 'sales_db' });
  });

  it('shows a collection stats popover when hovering a collection row (#178)', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections' && args.db === 'sales_db') {
        return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      }
      if (cmd === 'coll_stats')
        return Promise.resolve({
          count: 500, avgObjSize: 256, size: 128000, storageSize: 150000,
          nindexes: 2, totalIndexSize: 8192, capped: false,
        });
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        clusterHoverDelayMs={0}
      />
    );

    const dbNode = await screen.findByText('sales_db');
    fireEvent.click(dbNode);
    const collectionsFolder = await screen.findByText('Collections');
    fireEvent.click(collectionsFolder);
    const collText = await screen.findByText('customers');
    const collRow = collText.closest('div')!;
    fireEvent.mouseEnter(collRow);
    expect(await screen.findByTestId('coll-stats-card')).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith('coll_stats', { id: 'conn-1', db: 'sales_db', collection: 'customers' });
  });

  it('opens the Indexes view from the indexes folder label, and still expands it (#512)', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections' && args.db === 'sales_db') {
        return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      }
      if (cmd === 'list_indexes') return Promise.resolve([{ name: 'email_1', keys: '{"email":1}', unique: false, sparse: false }]);
      return Promise.resolve([]);
    });
    const onOpenIndexes = vi.fn();

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        onOpenIndexes={onOpenIndexes}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    fireEvent.click(await screen.findByText('sales_db'));
    fireEvent.click(await screen.findByText('Collections'));
    fireEvent.click(await screen.findByText('customers'));
    fireEvent.click(await screen.findByText('indexes'));

    expect(onOpenIndexes).toHaveBeenCalledWith('conn-1', 'sales_db', 'customers');
    expect(await screen.findByText('email_1')).toBeInTheDocument();

    // Clicking the label again opens the view again; it does not collapse the folder.
    fireEvent.click(screen.getByText('indexes'));
    expect(onOpenIndexes).toHaveBeenCalledTimes(2);
    expect(screen.getByText('email_1')).toBeInTheDocument();
  });

  it('shows an index stats popover when hovering an index row (#178)', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections' && args.db === 'sales_db') {
        return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      }
      if (cmd === 'list_indexes') {
        return Promise.resolve([
          { name: '_id_', keys: '{"_id":1}', unique: true, sparse: false },
          { name: 'email_1', keys: '{"email":1}', unique: false, sparse: false },
        ]);
      }
      if (cmd === 'index_stats')
        return Promise.resolve([
          { name: '_id_', sizeBytes: 4096, ops: 10, sinceMs: 0 },
          { name: 'email_1', sizeBytes: 2048, ops: 5, sinceMs: 0 },
        ]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        clusterHoverDelayMs={0}
      />
    );

    const dbNode = await screen.findByText('sales_db');
    fireEvent.click(dbNode);
    const collectionsFolder = await screen.findByText('Collections');
    fireEvent.click(collectionsFolder);
    const collNode = await screen.findByText('customers');
    fireEvent.click(collNode);
    const indexesFolder = await screen.findByText('indexes');
    fireEvent.click(indexesFolder);
    const indexText = await screen.findByText('email_1');
    const indexRow = indexText.closest('div')!;
    fireEvent.mouseEnter(indexRow);
    expect(await screen.findByTestId('index-stats-card')).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith('index_stats', { id: 'conn-1', db: 'sales_db', collection: 'customers' });
  });

  it('closes the db popover and opens the health popover moving from a database row to the connection row (#178)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([]);
      if (cmd === 'db_stats')
        return Promise.resolve({
          collections: 1, views: 0, objects: 1, avgObjSize: 1,
          dataSize: 1, storageSize: 1, indexes: 1, totalIndexSize: 1,
        });
      if (cmd === 'repl_set_status')
        return Promise.resolve({
          isReplicaSet: true, clusterType: 'replicaSet', set: 'rs0', myStateStr: 'PRIMARY', mongoVersion: '7.0.0',
          members: [
            { name: 'db1:27017', stateStr: 'PRIMARY', health: 1, self: true, uptimeSecs: 1, optimeDateMs: 1, pingMs: null, syncSource: '', lagSecs: null },
          ],
        });
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        clusterHoverDelayMs={0}
      />
    );

    const connRow = await screen.findByLabelText('Connection Mock DB');
    const dbRow = await screen.findByLabelText('Database sales_db');

    fireEvent.mouseEnter(dbRow);
    expect(await screen.findByTestId('db-stats-card')).toBeInTheDocument();

    fireEvent.mouseEnter(connRow);
    await waitFor(() => expect(screen.queryByTestId('db-stats-card')).toBeNull());
    expect(await screen.findByTestId('cluster-health-card')).toBeInTheDocument();
  });

  it('sorts collections by name before rendering', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases') {
        return Promise.resolve(['sales_db']);
      }
      if (cmd === 'list_collections' && args.db === 'sales_db') {
        return Promise.resolve([
          { name: 'zeta', type: 'collection' },
          { name: 'alpha', type: 'collection' },
          { name: 'orders10', type: 'collection' },
          { name: 'orders2', type: 'collection' },
        ]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    fireEvent.click(await screen.findByText('sales_db'));
    fireEvent.click(await screen.findByText('Collections'));

    const alpha = await screen.findByText('alpha');
    const orders2 = await screen.findByText('orders2');
    const orders10 = await screen.findByText('orders10');
    const zeta = await screen.findByText('zeta');

    expect(alpha.compareDocumentPosition(orders2)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect(orders2.compareDocumentPosition(orders10)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect(orders10.compareDocumentPosition(zeta)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  it('refreshes and expands a copy destination when the refresh nonce bumps', async () => {
    let collections: { name: string; type: string }[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'list_all_saved_queries') return Promise.resolve([]);
      if (cmd === 'list_databases') return Promise.resolve(['shop']);
      if (cmd === 'list_collections' && args.db === 'shop') return Promise.resolve(collections);
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const sidebar = (nonce: number) => (
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        refreshTarget={{ connectionId: 'conn-1', db: 'shop', expand: true }}
        refreshTargetNonce={nonce}
      />
    );

    const { rerender } = render(sidebar(0));
    await screen.findByText('shop');

    // The copy lands a new collection; bumping the nonce surfaces it without any
    // manual expansion, because the destination db + Collections folder auto-open.
    collections = [{ name: 'copied_orders', type: 'collection' }];
    rerender(<DialogProvider>{sidebar(1)}</DialogProvider>);

    expect(await screen.findByText('copied_orders')).toBeInTheDocument();
  });

  it('applies custom width inline style if width prop is provided', () => {
    const { container } = render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        width={350}
        onOpenSettings={() => {}}
      />
    );
    const sidebarEl = container.querySelector('.sidebar');
    expect(sidebarEl).toHaveStyle({ width: '350px' });
  });

  it('renders theme picker in footer', () => {
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );
    expect(screen.getByTestId('theme-picker')).toBeInTheDocument();
  });

  it('calls onOpenSettings when the Settings button is clicked', () => {
    const handleOpenSettings = vi.fn();
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={handleOpenSettings}
      />
    );
    const settingsBtn = screen.getByRole('button', { name: /open settings/i });
    fireEvent.click(settingsBtn);
    expect(handleOpenSettings).toHaveBeenCalledTimes(1);
  });

  it('displays collection count badge next to collections folder when database is expanded', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'list_databases') {
        return Promise.resolve(['analytics']);
      }
      if (cmd === 'list_collections') {
        return Promise.resolve([
          { name: 'events', type: 'collection' },
          { name: 'users', type: 'collection' },
        ]);
      }
      return Promise.reject(new Error(`Unhandled: ${cmd}`));
    });

    const activeConnections = [{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }];

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={activeConnections}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    // Find and expand Database
    const dbNode = await screen.findByText('analytics');
    fireEvent.click(dbNode);

    // Verify collections folder contains count "2"
    const collectionsFolder = await screen.findByText('Collections');
    expect(collectionsFolder).toBeInTheDocument();
    
    const countBadge = await screen.findByText('(2)');
    expect(countBadge).toBeInTheDocument();
  });

  it('displays indexes folder count badge next to indexes folder when collection is expanded', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'list_databases') {
        return Promise.resolve(['analytics']);
      }
      if (cmd === 'list_collections') {
        return Promise.resolve([{ name: 'users', type: 'collection' }]);
      }
      if (cmd === 'list_indexes') {
        return Promise.resolve([
          { name: '_id_', keys: '{"_id":1}', unique: true, sparse: false },
          { name: 'email_1', keys: '{"email":1}', unique: false, sparse: false },
          { name: 'status_1', keys: '{"status":1}', unique: false, sparse: false },
        ]);
      }
      return Promise.reject(new Error(`Unhandled: ${cmd}`));
    });

    const activeConnections = [{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }];

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={activeConnections}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    // Expand Database
    const dbNode = await screen.findByText('analytics');
    fireEvent.click(dbNode);

    // Expand Collections virtual folder
    const collectionsFolder = await screen.findByText('Collections');
    fireEvent.click(collectionsFolder);

    // Click on collection to expand indexes
    const collectionNode = await screen.findByText('users');
    fireEvent.click(collectionNode);

    // Verify indexes folder contains count "3"
    const indexesFolder = await screen.findByText('indexes');
    expect(indexesFolder).toBeInTheDocument();
    
    const countBadge = await screen.findByTestId('indexes-count');
    expect(countBadge).toHaveTextContent('(3)');
  });

  it('triggers context menu on empty space and handles selections', () => {
    const handleOpenModal = vi.fn();
    const handleOpenSettings = vi.fn();

    const { container } = render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[]}
        onOpenConnectionManager={handleOpenModal}
        onDisconnect={() => {}}
        onOpenSettings={handleOpenSettings}
      />
    );

    // Trigger right click on empty space container
    const sidebarEl = container.querySelector('.sidebar');
    expect(sidebarEl).toBeInTheDocument();
    fireEvent.contextMenu(sidebarEl!);

    // Check menu options
    const newConnOption = screen.getByText('New Connection');
    const settingsOption = screen.getByText('Settings');

    expect(newConnOption).toBeInTheDocument();
    expect(settingsOption).toBeInTheDocument();

    // Click "New Connection"
    fireEvent.click(newConnOption);
    expect(handleOpenModal).toHaveBeenCalledTimes(1);

    // Re-open context menu and click "Settings"
    fireEvent.contextMenu(sidebarEl!);
    fireEvent.click(screen.getByText('Settings'));
    expect(handleOpenSettings).toHaveBeenCalledTimes(1);
  });

  it('triggers context menu on connection node and handles actions', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'list_databases') {
        return Promise.resolve(['existing_db']);
      }
      if (cmd === 'list_collections') {
        return Promise.resolve([]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const activeConnections = [
      { id: 'uuid-1234', name: 'Mock DB Server', uri: 'mongodb://mock' },
    ];
    const handleOpenModal = vi.fn();
    const handleDisconnect = vi.fn();

    // Submit the in-app prompt modal with the given value.
    const submitPrompt = async (value: string) => {
      const input = await screen.findByTestId('dialog-input');
      fireEvent.change(input, { target: { value } });
      fireEvent.click(screen.getByTestId('dialog-confirm'));
    };

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={activeConnections}
        onOpenConnectionManager={handleOpenModal}
        onDisconnect={handleDisconnect}
        onOpenSettings={() => {}}
      />
    );

    // Wait for connection node to render
    const serverNode = await screen.findByText('Mock DB Server');
    expect(serverNode).toBeInTheDocument();

    // Right-click connection node
    const connectionHeader = serverNode.closest('div');
    expect(connectionHeader).toBeInTheDocument();
    fireEvent.contextMenu(connectionHeader!);

    // Verify context menu items
    const addDbOption = screen.getByText('Add Database');
    const manageOption = screen.getByText('Manage Connections');
    const disconnectOption = screen.getByText('Disconnect');

    expect(addDbOption).toBeInTheDocument();
    expect(manageOption).toBeInTheDocument();
    expect(disconnectOption).toBeInTheDocument();

    // Click Add Database, fill the in-app prompt, verify new db node renders
    fireEvent.click(addDbOption);
    await submitPrompt('created_db');
    const newDbNode = await screen.findByText('created_db');
    expect(newDbNode).toBeInTheDocument();

    // Now expand database "created_db" to reveal "collections" virtual folder
    fireEvent.click(newDbNode);
    
    // Wait for "collections" virtual folder to appear (waits for async toggleDb call)
    const collectionsFolder = await screen.findByText('Collections');
    expect(collectionsFolder).toBeInTheDocument();
    
    // Right-click database node
    fireEvent.contextMenu(newDbNode);
    const addCollOption = screen.getByText('Add Collection');
    expect(addCollOption).toBeInTheDocument();

    // Click Add Collection, fill the in-app prompt, verify collection node renders
    fireEvent.click(addCollOption);
    await submitPrompt('created_collection');

    // Expand collections folder
    fireEvent.click(collectionsFolder);

    const newCollNode = await screen.findByText('created_collection');
    expect(newCollNode).toBeInTheDocument();

    // Right-click collection to drop it
    fireEvent.contextMenu(newCollNode);
    expect(screen.queryByText('Drop Collection')).toBeNull();
    await openManageMenu();
    const dropCollOption = await screen.findByText('Drop Collection');
    fireEvent.click(dropCollOption);

    // The final drop stays disabled until the exact collection name is typed.
    await submitPrompt('created_collection');
    await waitFor(() => {
      expect(screen.queryByText('created_collection')).not.toBeInTheDocument();
    });

    // Re-trigger connection node context menu
    fireEvent.contextMenu(connectionHeader!);
    fireEvent.click(screen.getByText('Manage Connections'));
    expect(handleOpenModal).toHaveBeenCalledTimes(1);

    // Re-trigger connection node context menu
    fireEvent.contextMenu(connectionHeader!);
    fireEvent.click(screen.getByText('Disconnect'));
    expect(handleDisconnect).toHaveBeenCalledWith('uuid-1234');
  });

  it('opens Dump/Restore from the connection, database, and collection context menus', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') {
        return Promise.resolve(['sales_db']);
      }
      if (cmd === 'list_collections' && args.id === 'conn-1' && args.db === 'sales_db') {
        return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const handleOpenDump = vi.fn();
    const handleOpenRestore = vi.fn();

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Prod DB Server', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onOpenDump={handleOpenDump}
        onOpenRestore={handleOpenRestore}
      />
    );

    // Connection-level: Dump (server scope) and Restore.
    const serverNode = await screen.findByText('Prod DB Server');
    fireEvent.contextMenu(serverNode.closest('div')!);
    fireEvent.click(screen.getByTestId('ctx-dump-conn-1'));
    expect(handleOpenDump).toHaveBeenCalledWith('conn-1');

    fireEvent.contextMenu(serverNode.closest('div')!);
    fireEvent.click(screen.getByTestId('ctx-restore-conn-1'));
    expect(handleOpenRestore).toHaveBeenCalledWith('conn-1');

    // Database-level: Dump scoped to the database.
    const dbNode = await screen.findByText('sales_db');
    fireEvent.contextMenu(dbNode);
    fireEvent.click(screen.getByTestId('ctx-dump-db-conn-1-sales_db'));
    expect(handleOpenDump).toHaveBeenCalledWith('conn-1', 'sales_db');

    // Collection-level: Dump scoped to the collection.
    fireEvent.click(dbNode);
    const collectionsFolder = await screen.findByText('Collections');
    fireEvent.click(collectionsFolder);
    const collectionNode = await screen.findByText('customers');
    fireEvent.contextMenu(collectionNode);
    fireEvent.click(screen.getByTestId('ctx-dump-coll-conn-1-sales_db-customers'));
    expect(handleOpenDump).toHaveBeenCalledWith('conn-1', 'sales_db', 'customers');
  });

  it('opens Generate Data from the database and collection context menus (#91)', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') {
        return Promise.resolve(['sales_db']);
      }
      if (cmd === 'list_collections' && args.id === 'conn-1' && args.db === 'sales_db') {
        return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const handleOpenGenerate = vi.fn();

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Prod DB Server', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onOpenGenerate={handleOpenGenerate}
      />
    );

    // Database-level: starter-template generate.
    const dbNode = await screen.findByText('sales_db');
    fireEvent.contextMenu(dbNode);
    fireEvent.click(screen.getByTestId('ctx-generate-db-conn-1-sales_db'));
    expect(handleOpenGenerate).toHaveBeenCalledWith('conn-1', 'sales_db');

    // Collection-level: schema-seeded generate.
    fireEvent.click(dbNode);
    const collectionsFolder = await screen.findByText('Collections');
    fireEvent.click(collectionsFolder);
    const collectionNode = await screen.findByText('customers');
    fireEvent.contextMenu(collectionNode);
    fireEvent.click(screen.getByTestId('ctx-generate-coll-conn-1-sales_db-customers'));
    expect(handleOpenGenerate).toHaveBeenCalledWith('conn-1', 'sales_db', 'customers');
  });

  it('still shows Generate Data (unlike Dump) for a mock connection\'s collection entry (#91)', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') {
        return Promise.resolve(['sales_db']);
      }
      if (cmd === 'list_collections' && args.id === 'conn-1' && args.db === 'sales_db') {
        return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Sample (mqlens_demo)', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onOpenDump={vi.fn()}
        onOpenGenerate={vi.fn()}
      />
    );

    const dbNode = await screen.findByText('sales_db');
    // Database-level: Generate Data still offered where Dump is not.
    fireEvent.contextMenu(dbNode);
    expect(screen.queryByTestId('ctx-dump-db-conn-1-sales_db')).not.toBeInTheDocument();
    expect(screen.getByTestId('ctx-generate-db-conn-1-sales_db')).toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: 'Escape' });

    // Collection-level: same story.
    fireEvent.click(dbNode);
    const collectionsFolder = await screen.findByText('Collections');
    fireEvent.click(collectionsFolder);
    const collectionNode = await screen.findByText('customers');
    fireEvent.contextMenu(collectionNode);
    expect(screen.queryByTestId('ctx-dump-coll-conn-1-sales_db-customers')).not.toBeInTheDocument();
    expect(screen.getByTestId('ctx-generate-coll-conn-1-sales_db-customers')).toBeInTheDocument();
  });

  it('opens Validation Rules from the collection context menu', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') {
        return Promise.resolve(['sales_db']);
      }
      if (cmd === 'list_collections' && args.id === 'conn-1' && args.db === 'sales_db') {
        return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const handleEditValidation = vi.fn();

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Prod DB Server', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onEditValidation={handleEditValidation}
      />
    );

    const dbNode = await screen.findByText('sales_db');
    fireEvent.click(dbNode);
    const collectionsFolder = await screen.findByText('Collections');
    fireEvent.click(collectionsFolder);
    const collectionNode = await screen.findByText('customers');
    fireEvent.contextMenu(collectionNode);
    fireEvent.click(screen.getByText('Validation Rules'));
    expect(handleEditValidation).toHaveBeenCalledWith('conn-1', 'sales_db', 'customers');
  });

  it('hides Validation Rules for views but shows it for regular collections (#93)', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') {
        return Promise.resolve(['sales_db']);
      }
      if (cmd === 'list_collections' && args.id === 'conn-1' && args.db === 'sales_db') {
        return Promise.resolve([
          { name: 'customers', type: 'collection' },
          { name: 'active_users', type: 'view' },
        ]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Prod DB Server', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onEditValidation={vi.fn()}
      />
    );

    fireEvent.click(await screen.findByText('sales_db'));

    // Views live in their own folder — expand it and right-click the view row.
    fireEvent.click(await screen.findByText('Views'));
    const viewNode = await screen.findByText('active_users');
    fireEvent.contextMenu(viewNode);
    expect(screen.queryByText('Validation Rules')).not.toBeInTheDocument();
    expect(screen.getByText('Analyze Schema')).toBeInTheDocument();
    expect(screen.queryByText('Drop View')).toBeNull();
    await openManageMenu();
    expect(await screen.findByText('Drop View')).toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: 'Escape' });
    fireEvent.keyDown(document.body, { key: 'Escape' });

    // Regular collection still offers it.
    fireEvent.click(await screen.findByText('Collections'));
    const collectionNode = await screen.findByText('customers');
    fireEvent.contextMenu(collectionNode);
    expect(screen.getByText('Validation Rules')).toBeInTheDocument();
  });

  it('offers Indexes and Statistics in the collection menu', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections' && args.id === 'conn-1' && args.db === 'sales_db') {
        return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      }
      if (cmd === 'coll_stats') {
        return Promise.resolve({ count: 1234, size: 1000, avgObjSize: 100, storageSize: 4096, nindexes: 2, totalIndexSize: 8192 });
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    const onOpenIndexes = vi.fn();

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Prod DB Server', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onOpenIndexes={onOpenIndexes}
      />
    );

    fireEvent.click(await screen.findByText('sales_db'));
    fireEvent.click(await screen.findByText('Collections'));
    const collectionNode = await screen.findByText('customers');

    fireEvent.contextMenu(collectionNode);
    fireEvent.click(screen.getByText('Indexes'));
    expect(onOpenIndexes).toHaveBeenCalledWith('conn-1', 'sales_db', 'customers');

    fireEvent.contextMenu(collectionNode);
    fireEvent.click(screen.getByText('Statistics'));
    const card = await screen.findByTestId('coll-stats-card');
    await waitFor(() => expect(card.textContent).toContain('sales_db.customers'));
    expect(mockInvoke).toHaveBeenCalledWith('coll_stats', { id: 'conn-1', db: 'sales_db', collection: 'customers' });

    // Opened on purpose, it stays when the pointer passes through it or over
    // other rows, until dismissed.
    fireEvent.mouseEnter(card);
    fireEvent.mouseLeave(card);
    fireEvent.mouseEnter(screen.getByText('sales_db'));
    await new Promise((r) => setTimeout(r, 1000));
    expect(screen.getByTestId('coll-stats-card')).toHaveTextContent('sales_db.customers');
    fireEvent.keyDown(document.body, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByTestId('coll-stats-card')).toBeNull());
  });

  it('hides Validation Rules for time-series collections but shows it for regular collections (#93)', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') {
        return Promise.resolve(['sales_db']);
      }
      if (cmd === 'list_collections' && args.id === 'conn-1' && args.db === 'sales_db') {
        return Promise.resolve([
          { name: 'customers', type: 'collection' },
          { name: 'sensor_readings', type: 'timeseries' },
        ]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Prod DB Server', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onEditValidation={vi.fn()}
      />
    );

    fireEvent.click(await screen.findByText('sales_db'));
    fireEvent.click(await screen.findByText('Collections'));

    // Time-series collection: MongoDB rejects collMod validators on these.
    const tsNode = await screen.findByText('sensor_readings');
    fireEvent.contextMenu(tsNode);
    expect(screen.queryByText('Validation Rules')).not.toBeInTheDocument();
    expect(screen.getByText('Analyze Schema')).toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: 'Escape' });

    // Regular collection still offers it.
    const collectionNode = screen.getByText('customers');
    fireEvent.contextMenu(collectionNode);
    expect(screen.getByText('Validation Rules')).toBeInTheDocument();
  });

  it('hides Dump/Restore and Compare context-menu items for mock connections', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') {
        return Promise.resolve(['sales_db']);
      }
      if (cmd === 'list_collections' && args.id === 'conn-1' && args.db === 'sales_db') {
        return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Sample (mqlens_demo)', uri: 'mongodb://mock' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onOpenDump={vi.fn()}
        onOpenRestore={vi.fn()}
        onCompare={vi.fn()}
      />
    );

    // Connection-level: neither Dump nor Restore is offered.
    const serverNode = await screen.findByText('Sample (mqlens_demo)');
    fireEvent.contextMenu(serverNode.closest('div')!);
    expect(screen.queryByTestId('ctx-dump-conn-1')).not.toBeInTheDocument();
    expect(screen.queryByTestId('ctx-restore-conn-1')).not.toBeInTheDocument();
    // Close the menu before opening the next one.
    fireEvent.keyDown(document.body, { key: 'Escape' });

    // Database-level: no Dump item.
    const dbNode = await screen.findByText('sales_db');
    fireEvent.contextMenu(dbNode);
    expect(screen.queryByTestId('ctx-dump-db-conn-1-sales_db')).not.toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: 'Escape' });

    // Collection-level: no Dump item.
    fireEvent.click(dbNode);
    const collectionsFolder = await screen.findByText('Collections');
    fireEvent.click(collectionsFolder);
    const collectionNode = await screen.findByText('customers');
    fireEvent.contextMenu(collectionNode);
    expect(screen.queryByTestId('ctx-dump-coll-conn-1-sales_db-customers')).not.toBeInTheDocument();
    expect(screen.queryByText('Compare With…')).not.toBeInTheDocument();
  });

  it('creates, renames, and drops collections/databases via the backend for a real connection (C6/H6)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'list_databases') return Promise.resolve(['shop']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'orders', type: 'collection' }]);
      if (
        cmd === 'create_collection' ||
        cmd === 'rename_collection' ||
        cmd === 'drop_collection' ||
        cmd === 'rename_database' ||
        cmd === 'drop_database'
      ) return Promise.resolve();
      if (cmd === 'list_indexes') return Promise.resolve([]);
      return Promise.resolve([]);
    });

    // Drive the in-app dialog system instead of native prompt/confirm.
    const submitPrompt = async (value: string) => {
      const input = await screen.findByTestId('dialog-input');
      fireEvent.change(input, { target: { value } });
      fireEvent.click(screen.getByTestId('dialog-confirm'));
    };
    const clickConfirm = async () => {
      fireEvent.click(await screen.findByTestId('dialog-confirm'));
    };

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-real', name: 'Prod', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    // Connection auto-expands and loads its databases; expand the db → Collections folder.
    const dbNode = await screen.findByText('shop');
    fireEvent.click(dbNode);
    await screen.findByText('Collections');

    // Add Collection (real → create_collection invoke).
    fireEvent.contextMenu(dbNode);
    fireEvent.click(screen.getByText('Add Collection'));
    await submitPrompt('orders');
    await waitFor(() => {
      const c = calls.find((x) => x.cmd === 'create_collection');
      expect(c).toBeTruthy();
      expect(c.args).toMatchObject({ id: 'conn-real', database: 'shop', collection: 'orders' });
    });

    // Drop Collection (real → drop_collection invoke).
    fireEvent.click(screen.getByText('Collections'));
    const ordersNode = await screen.findByText('orders');
    fireEvent.contextMenu(ordersNode);
    fireEvent.click(screen.getByText('Rename Collection'));
    await submitPrompt('archived_orders');
    await waitFor(() => {
      const r = calls.find((x) => x.cmd === 'rename_collection');
      expect(r).toBeTruthy();
      // #188 Task 3: a normal connection's flow is unchanged — `confirmed`
      // rides along as `false` (the guard passes normal connections through
      // regardless) since there's no typed-name step to flip it to `true`.
      expect(r.args).toMatchObject({
        id: 'conn-real',
        database: 'shop',
        from: 'orders',
        to: 'archived_orders',
        confirmed: false,
      });
    });

    fireEvent.contextMenu(ordersNode);
    expect(screen.queryByText('Drop Collection')).toBeNull();
    await openManageMenu();
    fireEvent.click(await screen.findByText('Drop Collection'));
    await submitPrompt('orders');
    await waitFor(() => {
      const d = calls.find((x) => x.cmd === 'drop_collection');
      expect(d).toBeTruthy();
      expect(d.args).toMatchObject({ id: 'conn-real', database: 'shop', collection: 'orders', confirmed: false });
    });

    // Rename Database: in-app prompt for the new name, then a confirm dialog.
    fireEvent.contextMenu(dbNode);
    fireEvent.click(screen.getByText('Rename Database'));
    await submitPrompt('shop_archive');
    await clickConfirm();
    await waitFor(() => {
      const r = calls.find((x) => x.cmd === 'rename_database');
      expect(r).toBeTruthy();
      expect(r.args).toMatchObject({
        id: 'conn-real',
        from: 'shop',
        to: 'shop_archive',
        dropSource: true,
        confirmed: false,
      });
    });

    fireEvent.contextMenu(dbNode);
    expect(screen.queryByText('Drop Database')).toBeNull();
    await openManageMenu();
    fireEvent.click(await screen.findByText('Drop Database'));
    await submitPrompt('shop');
    await waitFor(() => {
      const d = calls.find((x) => x.cmd === 'drop_database');
      expect(d).toBeTruthy();
      expect(d.args).toMatchObject({ id: 'conn-real', database: 'shop', confirmed: false });
    });
  });

  it('requires typed-name confirmation for destructive ops on a confirm_destructive (production-safeguard) connection (#188 Task 3)', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'list_databases') return Promise.resolve(['shop']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'orders', type: 'collection' }]);
      if (
        cmd === 'rename_collection' ||
        cmd === 'drop_collection' ||
        cmd === 'rename_database' ||
        cmd === 'drop_database'
      ) return Promise.resolve();
      if (cmd === 'list_indexes') return Promise.resolve([]);
      return Promise.resolve([]);
    });

    // Drives the typed-name confirm dialog (a `prompt` request under the hood,
    // same DOM shape as `submitPrompt` above).
    const typeAndSubmit = async (value: string) => {
      const input = await screen.findByTestId('dialog-input');
      fireEvent.change(input, { target: { value } });
      fireEvent.click(screen.getByTestId('dialog-confirm'));
    };

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[
          { id: 'conn-real', name: 'Prod', uri: 'mongodb://localhost:27017', mode: 'confirm_destructive' },
        ]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    const dbNode = await screen.findByText('shop');
    fireEvent.click(dbNode);
    await screen.findByText('Collections');
    fireEvent.click(screen.getByText('Collections'));
    const ordersNode = await screen.findByText('orders');

    // Rename Collection: the typed-name step (confirming "orders") comes
    // FIRST, before the "enter new name" prompt even appears.
    fireEvent.contextMenu(ordersNode);
    fireEvent.click(screen.getByText('Rename Collection'));
    await typeAndSubmit('wrong_name');
    expect(await screen.findByTestId('dialog-error')).toHaveTextContent('Name does not match');
    expect(calls.find((x) => x.cmd === 'rename_collection')).toBeFalsy();
    await typeAndSubmit('orders'); // exact match -> proceeds to the "enter new name" prompt
    await typeAndSubmit('archived_orders');
    await waitFor(() => {
      const r = calls.find((x) => x.cmd === 'rename_collection');
      expect(r).toBeTruthy();
      expect(r.args).toMatchObject({
        id: 'conn-real',
        database: 'shop',
        from: 'orders',
        to: 'archived_orders',
        confirmed: true,
      });
    });

    // Drop Collection: wrong typed name -> no invoke; exact name -> invoke
    // with confirmed:true.
    fireEvent.contextMenu(ordersNode);
    expect(screen.queryByText('Drop Collection')).toBeNull();
    await openManageMenu();
    fireEvent.click(await screen.findByText('Drop Collection'));
    await typeAndSubmit('not_orders');
    expect(await screen.findByTestId('dialog-error')).toHaveTextContent('Name does not match');
    expect(calls.find((x) => x.cmd === 'drop_collection')).toBeFalsy();
    await typeAndSubmit('orders');
    await waitFor(() => {
      const d = calls.find((x) => x.cmd === 'drop_collection');
      expect(d).toBeTruthy();
      expect(d.args).toMatchObject({ id: 'conn-real', database: 'shop', collection: 'orders', confirmed: true });
    });

    // Rename Database: typed-name step (confirming "shop", the FROM side)
    // replaces the ordinary yes/no confirm.
    fireEvent.contextMenu(dbNode);
    fireEvent.click(screen.getByText('Rename Database'));
    await typeAndSubmit('shop_archive');
    await typeAndSubmit('wrong_db');
    expect(await screen.findByTestId('dialog-error')).toHaveTextContent('Name does not match');
    expect(calls.find((x) => x.cmd === 'rename_database')).toBeFalsy();
    await typeAndSubmit('shop');
    await waitFor(() => {
      const r = calls.find((x) => x.cmd === 'rename_database');
      expect(r).toBeTruthy();
      expect(r.args).toMatchObject({
        id: 'conn-real',
        from: 'shop',
        to: 'shop_archive',
        dropSource: true,
        confirmed: true,
      });
    });

    // Drop Database: wrong typed name -> no invoke; exact name -> invoke
    // with confirmed:true.
    fireEvent.contextMenu(dbNode);
    expect(screen.queryByText('Drop Database')).toBeNull();
    await openManageMenu();
    fireEvent.click(await screen.findByText('Drop Database'));
    await typeAndSubmit('wrong_db');
    expect(await screen.findByTestId('dialog-error')).toHaveTextContent('Name does not match');
    expect(calls.find((x) => x.cmd === 'drop_database')).toBeFalsy();
    await typeAndSubmit('shop');
    await waitFor(() => {
      const d = calls.find((x) => x.cmd === 'drop_database');
      expect(d).toBeTruthy();
      expect(d.args).toMatchObject({ id: 'conn-real', database: 'shop', confirmed: true });
    });
  });

  it('shows pinned collections from storage in the Pinned section', async () => {
    localStorage.setItem(
      'mqlens_pinned_collections',
      JSON.stringify([
        { kind: 'collection', connectionName: 'Local', db: 'sales_db', collection: 'orders' },
      ]),
    );

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Local', uri: 'mongodb://localhost' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /pinned/i }));
    expect(await screen.findByText('orders')).toBeInTheDocument();
    expect(screen.getByText('sales_db')).toBeInTheDocument();
  });

  it('(Phase 3 Task 6c) a storage event for the pins key refreshes pinned items from another window; an unrelated key is ignored', async () => {
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Local', uri: 'mongodb://localhost' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /pinned/i }));
    expect(screen.queryByText('orders')).not.toBeInTheDocument();

    // A DIFFERENT window wrote to an UNRELATED localStorage key — jsdom only
    // fires `storage` via a manual dispatch (real browsers fire it natively
    // on every OTHER window; never on the window that made the write, which
    // is what the in-window PINNED_CHANGED_EVENT already covers). Must not
    // force a reload.
    localStorage.setItem('some_other_key', 'x');
    window.dispatchEvent(new StorageEvent('storage', { key: 'some_other_key', newValue: 'x' }));
    expect(screen.queryByText('orders')).not.toBeInTheDocument();

    // Another window pinned something and wrote the pins key.
    localStorage.setItem(
      'mqlens_pinned_collections',
      JSON.stringify([
        { kind: 'collection', connectionName: 'Local', db: 'sales_db', collection: 'orders' },
      ]),
    );
    window.dispatchEvent(new StorageEvent('storage', { key: 'mqlens_pinned_collections' }));

    expect(await screen.findByText('orders')).toBeInTheDocument();
  });

  it('says so when a database cannot list its collections (#327)', async () => {
    // The silence was half the bug. A server whose `listCollections` reply the
    // driver cannot read left the tree empty with only a console line — which
    // reads as "this database has no collections", and is flatly contradicted
    // by the database's own popover reporting the real count from `dbStats`.
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') {
        return Promise.reject(new Error('Failed to list collections: missing field `readOnly`'));
      }
      return Promise.resolve([]);
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Local', uri: 'mongodb://localhost' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    fireEvent.click(await screen.findByText('sales_db'));

    // The database is named, so the user knows which one, and the server's own
    // words are kept — they are what makes this diagnosable at all.
    const toast = await screen.findByText(/Could not list collections in sales_db/);
    expect(toast).toHaveTextContent('missing field `readOnly`');
  });


  it('pins a connection from the context menu and shows a toast', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      return Promise.resolve([]);
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Local', uri: 'mongodb://localhost' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    const serverNode = await screen.findByText('Local');
    fireEvent.contextMenu(serverNode.closest('div')!);
    fireEvent.click(screen.getByText('Pin to sidebar'));

    expect(await screen.findByTestId('pinned-item-conn::Local')).toBeInTheDocument();
    expect(screen.getByText('Pinned to sidebar')).toBeInTheDocument();
    expect(JSON.parse(localStorage.getItem('mqlens_pinned_collections')!)).toEqual([
      { kind: 'connection', connectionName: 'Local' },
    ]);
  });

  it('refuses to pin a connection the user never saved (#369 review)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      return Promise.resolve([]);
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[
          {
            id: 'conn-1',
            name: 'Trial',
            uri: 'mongodb://localhost',
            profileId: 'ephemeral:11111111-2222-3333-4444-555555555555',
          },
        ]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    const serverNode = await screen.findByText('Trial');
    fireEvent.contextMenu(serverNode.closest('div')!);
    fireEvent.click(screen.getByText('Pin to sidebar'));

    // Pins are stored by name and resolved after a restart against SAVED
    // profiles, so a shortcut to a connection that was never saved could only
    // ever come back as "no saved connection". Refused, with the reason said
    // out loud rather than a click that appears to do nothing.
    expect(await screen.findByText(/before pinning it/i)).toBeInTheDocument();
    expect(screen.queryByTestId('pinned-item-conn::Trial')).toBeNull();
    expect(localStorage.getItem('mqlens_pinned_collections')).toBeNull();
  });

  it('still pins a connection that has a saved profile', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      return Promise.resolve([]);
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[
          { id: 'conn-1', name: 'Local', uri: 'mongodb://localhost', profileId: 'profile-1' },
        ]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    const serverNode = await screen.findByText('Local');
    fireEvent.contextMenu(serverNode.closest('div')!);
    fireEvent.click(screen.getByText('Pin to sidebar'));

    // The guard must read the ephemeral marker, not merely the presence of a
    // profile id — every saved connection carries one too.
    expect(await screen.findByTestId('pinned-item-conn::Local')).toBeInTheDocument();
  });

  it('decides by connection, not by a display name a saved profile also uses', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      return Promise.resolve([]);
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[
          { id: 'conn-saved', name: 'Prod', uri: 'mongodb://saved', profileId: 'profile-1' },
          {
            id: 'conn-trial',
            name: 'Prod',
            uri: 'mongodb://trial',
            profileId: 'ephemeral:11111111-2222-3333-4444-555555555555',
          },
        ]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    // Duplicate profile names are supported and a trial connection's name is
    // editable, so the two rows can collide. Looking the name up would find the
    // saved connection first and wave this through — and the shortcut, which
    // stores only the name, would then resolve to the wrong server.
    const rows = await screen.findAllByText('Prod');
    fireEvent.contextMenu(rows[1].closest('div')!);
    fireEvent.click(screen.getByText('Pin to sidebar'));

    expect(await screen.findByText(/before pinning it/i)).toBeInTheDocument();
    expect(localStorage.getItem('mqlens_pinned_collections')).toBeNull();
  });

  it('opens a saved shortcut against the saved server, not a trial one sharing its name', async () => {
    localStorage.setItem(
      'mqlens_pinned_collections',
      JSON.stringify([{ kind: 'connection', connectionName: 'Prod' }]),
    );
    const onConnectProfile = vi.fn().mockResolvedValue('conn-saved');
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([{ id: 'profile-1', name: 'Prod', uri: 'mongodb://saved' }]);
      }
      return Promise.resolve([]);
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[
          {
            id: 'conn-trial',
            name: 'Prod',
            uri: 'mongodb://trial',
            profileId: 'ephemeral:11111111-2222-3333-4444-555555555555',
          },
        ]}
        onConnectProfile={onConnectProfile}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    // The shortcut stores only a name, and the trial connection has been given
    // that same name. Answering with the open trial session would run a
    // shortcut made for the saved server against a different one.
    fireEvent.click(screen.getByRole('button', { name: /pinned/i }));
    fireEvent.click(await screen.findByTestId('pinned-item-conn::Prod'));

    await waitFor(() => expect(onConnectProfile).toHaveBeenCalled());
    expect(onConnectProfile.mock.calls[0][0]).toMatchObject({ id: 'profile-1', uri: 'mongodb://saved' });
  });

  it('cannot unpin a saved shortcut from a trial row that shares its name', async () => {
    localStorage.setItem(
      'mqlens_pinned_collections',
      JSON.stringify([{ kind: 'connection', connectionName: 'Prod' }]),
    );
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      return Promise.resolve([]);
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[
          {
            id: 'conn-trial',
            name: 'Prod',
            uri: 'mongodb://trial',
            profileId: 'ephemeral:11111111-2222-3333-4444-555555555555',
          },
        ]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    // Shortcut keys carry only a name, so the saved pin already looks "pinned"
    // from this trial row and the menu offers Unpin. An addition-only guard
    // would have let that delete the saved profile's shortcut. Nothing is
    // trapped by refusing both directions: a shortcut can never have been made
    // from a trial row in the first place.
    const rows = await screen.findAllByText('Prod');
    fireEvent.contextMenu(rows[rows.length - 1].closest('div')!);
    fireEvent.click(screen.getByText(/unpin|pin to sidebar/i));

    expect(JSON.parse(localStorage.getItem('mqlens_pinned_collections')!)).toEqual([
      { kind: 'connection', connectionName: 'Prod' },
    ]);
  });

  it('shows empty-state hint when pinned section has no items', async () => {
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Local', uri: 'mongodb://localhost' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /pinned/i }));
    expect(
      screen.getByText('Right-click a connection, database, or collection → Pin to sidebar'),
    ).toBeInTheDocument();
  });

  it('auto-connects when opening a pinned collection while offline', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([
          { id: 'prof-1', name: 'Local', uri: 'mongodb://localhost:27017' },
        ]);
      }
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      return Promise.resolve([]);
    });

    localStorage.setItem(
      'mqlens_pinned_collections',
      JSON.stringify([
        {
          kind: 'collection',
          connectionName: 'Local',
          db: 'sales_db',
          collection: 'orders',
        },
      ]),
    );

    const onSelectCollection = vi.fn();
    const onConnectProfile = vi.fn().mockResolvedValue('conn-new');

    render(
      <Sidebar
        onSelectCollection={onSelectCollection}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onConnectProfile={onConnectProfile}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /pinned/i }));
    fireEvent.click(await screen.findByTestId('pinned-item-coll::Local::sales_db::orders'));

    // The auto-connect chain (connect profile → select collection) crosses two
    // awaits; under CI's coverage instrumentation the default 1s can flake.
    await waitFor(
      () => {
        expect(onConnectProfile).toHaveBeenCalledWith(
          expect.objectContaining({ id: 'prof-1', name: 'Local' }),
        );
        expect(onSelectCollection).toHaveBeenCalledWith('conn-new', 'sales_db', 'orders');
      },
      { timeout: 5000 },
    );
  });

  it('shows a color dot for tagged active connections', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'list_all_saved_queries') return Promise.resolve([]);
      if (cmd === 'list_databases') {
        if (args.id === 'conn-1') return Promise.resolve(['sales_db']);
      }
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Staging', uri: 'mongodb://staging', color_tag: '#3b82f6' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    expect(await screen.findByLabelText('Connection color')).toBeInTheDocument();
    expect(screen.getByText('Staging')).toBeInTheDocument();
  });

  it('opens a new GridFS bucket from the sidebar when none exist', async () => {
    const onOpenGridfs = vi.fn();
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_databases') {
        if (args.id === 'conn-1') return Promise.resolve(['demo']);
      }
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Local', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onOpenGridfs={onOpenGridfs}
      />
    );

    fireEvent.click(await screen.findByText('demo'));
    fireEvent.click(await screen.findByText('GridFS Buckets'));

    fireEvent.click(screen.getByTestId('gridfs-open-bucket-conn-1-demo'));
    const input = await screen.findByTestId('dialog-input');
    fireEvent.change(input, { target: { value: 'uploads' } });
    fireEvent.click(screen.getByTestId('dialog-confirm'));

    await waitFor(() => {
      expect(onOpenGridfs).toHaveBeenCalledWith('conn-1', 'demo', 'uploads');
    });
  });

  it('shows New Bucket on GridFS Buckets context menu, not empty-space items', async () => {
    const onOpenGridfs = vi.fn();
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_databases') {
        if (args.id === 'conn-1') return Promise.resolve(['demo']);
      }
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Local', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onOpenGridfs={onOpenGridfs}
      />
    );

    fireEvent.click(await screen.findByText('demo'));
    const gridfsRow = await screen.findByText('GridFS Buckets');
    fireEvent.contextMenu(gridfsRow);

    expect(screen.getByText('New Bucket')).toBeInTheDocument();
    expect(screen.queryByText('New Connection')).toBeNull();
    expect(screen.queryByText('Settings')).toBeNull();
  });

  it('shows New Collection on Collections context menu, not empty-space items', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_databases') {
        if (args.id === 'conn-1') return Promise.resolve(['demo']);
      }
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Local', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    fireEvent.click(await screen.findByText('demo'));
    fireEvent.contextMenu(await screen.findByText('Collections'));

    expect(screen.getByText('New Collection')).toBeInTheDocument();
    expect(screen.queryByText('New Connection')).toBeNull();
    expect(screen.queryByText('Settings')).toBeNull();
  });

  it('shows Create View on Views context menu, not empty-space items', async () => {
    const onCreateView = vi.fn();
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_databases') {
        if (args.id === 'conn-1') return Promise.resolve(['demo']);
      }
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Local', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onCreateView={onCreateView}
      />
    );

    fireEvent.click(await screen.findByText('demo'));
    fireEvent.contextMenu(await screen.findByText('Views'));

    expect(screen.getByText('Create View')).toBeInTheDocument();
    expect(screen.queryByText('New Connection')).toBeNull();
    expect(screen.queryByText('Settings')).toBeNull();
  });

  it('shows Refresh Database on System context menu, not empty-space items', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_databases') {
        if (args.id === 'conn-1') return Promise.resolve(['demo']);
      }
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Local', uri: 'mongodb://localhost:27017' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />
    );

    fireEvent.click(await screen.findByText('demo'));
    fireEvent.contextMenu(await screen.findByText('System'));

    expect(screen.getByText('Refresh Database')).toBeInTheDocument();
    expect(screen.queryByText('New Connection')).toBeNull();
    expect(screen.queryByText('Settings')).toBeNull();
  });

  it('renders sidebar section headings from the active locale (#123)', async () => {
    // i18next is initialised to en in src/test/setup.ts; switch for this case.
    const { i18next } = await import('@/lib/i18n');
    await i18next.changeLanguage('de');
    try {
      render(
        <Sidebar
          onSelectCollection={() => {}}
          onSelectIndex={() => {}}
          activeCollection={null}
          activeConnections={[]}
          onOpenConnectionManager={() => {}}
          onDisconnect={() => {}}
          onOpenSettings={() => {}}
        />,
      );
      expect(screen.getByText('VERBINDUNGEN')).toBeInTheDocument();
    } finally {
      await i18next.changeLanguage('en');
    }
  });
});

describe('opening additional collection tabs (#206)', () => {
  const activeConn = { id: 'c1', name: 'Local', uri: 'mongodb://mock', profileId: 'p1' };

  // Expansion sequence mirrors the existing tests in this file that click a db
  // row to reveal the "Collections" virtual folder, then click it to reveal
  // collection rows (see "shows a collection stats popover..." above).
  const renderWithCollection = (
    onSelectCollection: (...a: any[]) => void,
    isCollectionOpen: (connectionId: string, db: string, collection: string) => boolean = () => true,
  ) => {
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'list_all_saved_queries') return Promise.resolve([]);
      if (cmd === 'list_databases') return Promise.resolve(['app']);
      if (cmd === 'list_collections' && args?.db === 'app') {
        return Promise.resolve([{ name: 'orders', type: 'collection' }]);
      }
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.resolve([]);
    });
    return render(
      <Sidebar
        onSelectCollection={onSelectCollection}
        isCollectionOpen={isCollectionOpen}
        onSelectIndex={() => {}}
        activeCollection={{ connectionId: 'c1', db: 'app', collection: 'orders' }}
        activeConnections={[activeConn]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );
  };

  // Reveal the 'orders' collection row and return it.
  const revealOrders = async () => {
    fireEvent.click(await screen.findByText('app'));          // expand db -> "Collections" folder
    fireEvent.click(await screen.findByText('Collections'));  // expand folder -> collection rows
    return screen.findByText('orders');
  };

  it('"Open in New Tab" calls onSelectCollection with { newTab: true }', async () => {
    const onSelect = vi.fn();
    renderWithCollection(onSelect);
    const coll = await revealOrders();
    fireEvent.contextMenu(coll);
    const item = await screen.findByText('Open in New Tab');
    fireEvent.click(item);
    expect(onSelect).toHaveBeenCalledWith('c1', 'app', 'orders', undefined, { newTab: true });
  });

  it('double-clicking an already-open collection opens a new tab', async () => {
    const onSelect = vi.fn();
    renderWithCollection(onSelect, () => true); // collection already open
    const coll = await revealOrders();
    fireEvent.mouseDown(coll, { detail: 1 });
    fireEvent.doubleClick(coll);
    expect(onSelect).toHaveBeenCalledWith('c1', 'app', 'orders', undefined, { newTab: true });
  });

  it('double-clicking a cold (not-yet-open) collection does NOT open a second tab', async () => {
    const onSelect = vi.fn();
    renderWithCollection(onSelect, () => false); // collection not open at press
    const coll = await revealOrders();
    fireEvent.mouseDown(coll, { detail: 1 });
    fireEvent.doubleClick(coll);
    // No { newTab: true } call — the leading single-click (not fired here) would
    // have opened the sole tab; the double-click must be a no-op.
    expect(onSelect).not.toHaveBeenCalledWith(
      'c1', 'app', 'orders', undefined, { newTab: true },
    );
  });
});

describe('Sidebar: commands a server connection cannot run', () => {
  it('disables the menu entries for blocked commands, and only those', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    const blocked = new Set(['start_dump_task', 'drop_database']);
    const handleOpenDump = vi.fn();

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Remote Orders', uri: '' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onOpenDump={handleOpenDump}
        onOpenGenerate={() => {}}
        isCommandBlocked={(id, command) => id === 'conn-1' && blocked.has(command)}
      />
    );

    const dbNode = await screen.findByText('sales_db');
    fireEvent.contextMenu(dbNode);
    const dump = screen.getByTestId('ctx-dump-db-conn-1-sales_db');
    expect(dump).toHaveAttribute('data-disabled');
    expect(dump).toHaveAttribute('title', 'Not available on MQLens Server yet');
    await openManageMenu();
    expect(await screen.findByRole('menuitem', { name: /Drop Database/i })).toHaveAttribute('data-disabled');
    expect(screen.getByTestId('ctx-generate-db-conn-1-sales_db')).not.toHaveAttribute('data-disabled');
    fireEvent.click(dump);
    expect(handleOpenDump).not.toHaveBeenCalled();
  });
});

describe('Sidebar: an action the role rules out', () => {
  it('says the role is why, not the server', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.resolve([]);
    });
    const blocked = new Set(['start_dump_task', 'drop_database']);

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Remote Orders', uri: '' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onOpenDump={() => {}}
        isCommandBlocked={(id, command) => id === 'conn-1' && blocked.has(command)}
        isBlockedByRole={(id, command) => id === 'conn-1' && command === 'drop_database'}
      />
    );

    fireEvent.contextMenu(await screen.findByText('sales_db'));
    expect(screen.getByTestId('ctx-dump-db-conn-1-sales_db')).toHaveAttribute(
      'title',
      'Not available on MQLens Server yet'
    );
    await openManageMenu();
    expect(await screen.findByRole('menuitem', { name: /Drop Database/i })).toHaveAttribute(
      'title',
      'Your role on this MQLens Server connection does not allow this'
    );
  });
});

describe('Sidebar: a copy destination the role cannot write to', () => {
  // A viewer can copy from a server connection but not into it, so its paste
  // targets are closed, saying the role is why.
  it('closes paste on a connection whose role cannot write', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'list_databases') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([]);
      return Promise.resolve([]);
    });
    const handlePaste = vi.fn();

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Remote Orders', uri: '' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        canPaste
        onPasteInto={handlePaste}
        isCommandBlocked={(id, command) => id === 'conn-1' && command === 'insert_document'}
        isBlockedByRole={(id, command) => id === 'conn-1' && command === 'insert_document'}
      />
    );

    fireEvent.contextMenu(await screen.findByText('sales_db'));
    const paste = await screen.findByRole('menuitem', { name: /Paste here/i });
    expect(paste).toHaveAttribute('data-disabled');
    expect(paste).toHaveAttribute('title', 'Your role on this MQLens Server connection does not allow this');
    fireEvent.click(paste);
    expect(handlePaste).not.toHaveBeenCalled();
  });
});

describe('Sidebar: server connection badge', () => {
  it('marks a connection made through an MQLens Server, naming the account', async () => {
    mockInvoke.mockImplementation((cmd) =>
      cmd === 'list_databases' ? Promise.resolve([]) : Promise.reject(new Error(`Unhandled mock: ${cmd}`)),
    );
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[
          { id: 'conn-1', name: 'Remote Orders', uri: '' },
          { id: 'conn-2', name: 'Local', uri: 'mongodb://localhost' },
        ]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        serverAccountFor={(id) => (id === 'conn-1' ? 'Work' : undefined)}
      />
    );

    const badges = await screen.findAllByTestId('connection-server-badge');
    expect(badges).toHaveLength(1);
    expect(badges[0]).toHaveAttribute('title', 'Through the MQLens Server account Work');
  });
});

describe('Sidebar: inline tree buttons for blocked commands', () => {
  it('disables the inline new-collection and GridFS bucket controls', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    const blocked = new Set(['create_collection', 'list_gridfs_files']);

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Remote Orders', uri: '' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        isCommandBlocked={(id, command) => id === 'conn-1' && blocked.has(command)}
      />
    );

    fireEvent.click(await screen.findByText('sales_db'));
    const newCollection = await screen.findByTestId('collections-new-conn-1-sales_db');
    expect(newCollection).toBeDisabled();
    expect(newCollection).toHaveAttribute('title', 'Not available on MQLens Server yet');
    expect(screen.getByTestId('gridfs-new-bucket-conn-1-sales_db')).toBeDisabled();
    fireEvent.click(screen.getByText('GridFS Buckets'));
    expect(screen.queryByTestId('gridfs-open-bucket-conn-1-sales_db')).not.toBeInTheDocument();
  });
});

describe('Sidebar: validation rules and GridFS buckets on a server connection', () => {
  it('disables Validation Rules and opening a bucket when their commands are blocked', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') {
        return Promise.resolve([
          { name: 'customers', type: 'collection' },
          { name: 'fs.files', type: 'collection' },
          { name: 'fs.chunks', type: 'collection' },
        ]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    const blocked = new Set(['set_validator', 'list_gridfs_files']);
    const onOpenGridfs = vi.fn();

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Remote Orders', uri: '' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onEditValidation={() => {}}
        onOpenGridfs={onOpenGridfs}
        isCommandBlocked={(id, command) => id === 'conn-1' && blocked.has(command)}
      />
    );

    fireEvent.click(await screen.findByText('sales_db'));
    fireEvent.click(await screen.findByText('Collections'));
    fireEvent.contextMenu(await screen.findByText('customers'));
    expect(screen.getByRole('menuitem', { name: /Validation Rules/i })).toHaveAttribute('data-disabled');

    fireEvent.click(screen.getByText('GridFS Buckets'));
    fireEvent.click(await screen.findByText('fs'));
    expect(onOpenGridfs).not.toHaveBeenCalled();
  });
});

describe('Sidebar: views whose main command is blocked', () => {
  it('disables schema analysis, user management and monitoring', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') return Promise.resolve(['sales_db']);
      if (cmd === 'list_collections') return Promise.resolve([{ name: 'customers', type: 'collection' }]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    const blocked = new Set(['analyze_schema', 'list_users', 'server_status', 'repl_set_status', 'get_profiling_status']);

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Remote Orders', uri: '' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onAnalyzeSchema={() => {}}
        onOpenUsers={() => {}}
        onOpenMonitoring={() => {}}
        isCommandBlocked={(id, command) => id === 'conn-1' && blocked.has(command)}
      />
    );

    const serverNode = await screen.findByText('Remote Orders');
    fireEvent.contextMenu(serverNode.closest('div')!);
    expect(screen.getByRole('menuitem', { name: /Monitor/i })).toHaveAttribute('data-disabled');
    expect(screen.getByRole('menuitem', { name: /Manage Users/i })).toHaveAttribute('data-disabled');
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });

    const dbNode = await screen.findByText('sales_db');
    fireEvent.contextMenu(dbNode);
    expect(screen.getByRole('menuitem', { name: /Manage Users/i })).toHaveAttribute('data-disabled');
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });

    fireEvent.click(dbNode);
    fireEvent.click(await screen.findByText('Collections'));
    fireEvent.contextMenu(await screen.findByText('customers'));
    expect(screen.getByRole('menuitem', { name: /Analyze Schema/i })).toHaveAttribute('data-disabled');
  });
});

describe('Sidebar: monitoring with some of its reads blocked', () => {
  it('keeps Monitor available while any monitoring read is', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'list_databases' && args.id === 'conn-1') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[{ id: 'conn-1', name: 'Remote Orders', uri: '' }]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
        onOpenMonitoring={() => {}}
        isCommandBlocked={(id, command) => id === 'conn-1' && command === 'server_status'}
      />
    );

    const serverNode = await screen.findByText('Remote Orders');
    fireEvent.contextMenu(serverNode.closest('div')!);
    expect(screen.getByRole('menuitem', { name: /Monitor/i })).not.toHaveAttribute('data-disabled');
  });

  describe('Settings → Behavior: expand collections when a database is opened', () => {
    const openDatabase = async () => {
      mockInvoke.mockImplementation((cmd) => {
        if (cmd === 'list_databases') return Promise.resolve(['analytics']);
        if (cmd === 'list_collections') {
          return Promise.resolve([{ name: 'events', type: 'collection' }]);
        }
        return Promise.reject(new Error(`Unhandled: ${cmd}`));
      });
      render(
        <Sidebar
          onSelectCollection={() => {}}
          onSelectIndex={() => {}}
          activeCollection={null}
          activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
          onOpenConnectionManager={() => {}}
          onDisconnect={() => {}}
          onOpenSettings={() => {}}
        />
      );
      fireEvent.click(await screen.findByText('analytics'));
      await screen.findByText('Collections');
    };

    it('leaves the Collections folder closed by default', async () => {
      await openDatabase();
      await screen.findByText('(1)');
      expect(screen.queryByText('events')).not.toBeInTheDocument();
    });

    it('opens the Collections folder for a database opened from its pinned shortcut', async () => {
      localStorage.setItem('mqlens.behavior', JSON.stringify({ expandCollectionsOnDbOpen: true }));
      localStorage.setItem(
        'mqlens_pinned_collections',
        JSON.stringify([{ kind: 'database', connectionName: 'Mock DB', db: 'analytics' }]),
      );
      mockInvoke.mockImplementation((cmd) => {
        if (cmd === 'list_databases') return Promise.resolve(['analytics']);
        if (cmd === 'list_collections') return Promise.resolve([{ name: 'events', type: 'collection' }]);
        return Promise.reject(new Error(`Unhandled: ${cmd}`));
      });
      render(
        <Sidebar
          onSelectCollection={() => {}}
          onSelectIndex={() => {}}
          activeCollection={null}
          activeConnections={[{ id: 'conn-1', name: 'Mock DB', uri: 'mongodb://mock' }]}
          onOpenConnectionManager={() => {}}
          onDisconnect={() => {}}
          onOpenSettings={() => {}}
        />
      );
      fireEvent.click(screen.getByRole('button', { name: /pinned/i }));
      fireEvent.click(await screen.findByTestId(/^pinned-item-/));
      expect(await screen.findByText('events')).toBeInTheDocument();
    });

    it('opens the Collections folder with the database when enabled', async () => {
      localStorage.setItem('mqlens.behavior', JSON.stringify({ expandCollectionsOnDbOpen: true }));
      await openDatabase();
      expect(await screen.findByText('events')).toBeInTheDocument();
    });
  });
});

describe('Sidebar: folders section in the custom connection order', () => {
  const profiles = [
    { id: 'p-a', name: 'Alpha', uri: 'mongodb://a' },
    { id: 'p-b', name: 'Bravo', uri: 'mongodb://b' },
    { id: 'p-c', name: 'Charlie', uri: 'mongodb://c' },
  ];
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(profiles);
      return Promise.resolve([]);
    });
  });
  const mount = () =>
    render(
      <Sidebar
        onSelectCollection={() => {}}
        onSelectIndex={() => {}}
        activeCollection={null}
        activeConnections={[]}
        onOpenConnectionManager={() => {}}
        onDisconnect={() => {}}
        onOpenSettings={() => {}}
      />,
    );
  const shown = () =>
    screen.getAllByText(/^(Alpha|Bravo|Charlie)$/).map((el) => el.textContent);

  it('shows the root connections in the custom order, name order when none was set', async () => {
    mount();
    fireEvent.click(screen.getByRole('button', { name: /folders/i }));
    await screen.findByText('Charlie');
    expect(shown()).toEqual(['Alpha', 'Bravo', 'Charlie']);
  });

  it('shows the saved order and follows a reorder from another window', async () => {
    localStorage.setItem('mqlens_connection_order', JSON.stringify(['p-c', 'p-a', 'p-b']));
    mount();
    fireEvent.click(screen.getByRole('button', { name: /folders/i }));
    await screen.findByText('Charlie');
    expect(shown()).toEqual(['Charlie', 'Alpha', 'Bravo']);
    localStorage.setItem('mqlens_connection_order', JSON.stringify(['p-b', 'p-c', 'p-a']));
    window.dispatchEvent(new StorageEvent('storage', { key: 'mqlens_connection_order' }));
    await waitFor(() => expect(shown()).toEqual(['Bravo', 'Charlie', 'Alpha']));
  });
});
