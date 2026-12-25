import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, within, act } from '@testing-library/react';
import { QuickStart } from '../QuickStart';
import type { ConnectionProfile } from '../../lib/connection';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...a: any[]) => invokeMock(...a) }));
vi.mock('@tauri-apps/api/path', () => ({ appConfigDir: () => Promise.resolve('/tmp/MQLens') }));

const profiles: ConnectionProfile[] = [
  { id: 'b', name: 'beta', uri: 'mongodb://localhost:27017' },
  { id: 'a', name: 'alpha', uri: 'mongodb+srv://a.x9k2.mongodb.net/db' },
];

function setup(over: Partial<React.ComponentProps<typeof QuickStart>> = {}) {
  return render(
    <QuickStart
      onConnect={vi.fn()}
      onOpenSettings={vi.fn()}
      onQuickConnect={vi.fn()}
      onLoadSampleData={vi.fn()}
      activeConnections={[]}
      profilesRefreshKey={0}
      {...over}
    />
  );
}

describe('QuickStart', () => {
  beforeEach(() => { vi.clearAllMocks(); localStorage.clear(); });

  it('shows the empty state and Load Sample Data when there are no profiles', async () => {
    invokeMock.mockResolvedValueOnce([]);
    setup();
    expect(await screen.findByText('No saved connections yet')).toBeInTheDocument();
    expect(screen.getByTestId('qs-load-sample')).toBeInTheDocument();
  });

  it('renders one card per profile, sorted by name, and hides Load Sample Data', async () => {
    invokeMock.mockResolvedValueOnce(profiles);
    setup();
    expect(await screen.findByText('alpha')).toBeInTheDocument();
    expect(screen.getByText('beta')).toBeInTheDocument();
    expect(screen.queryByTestId('qs-load-sample')).not.toBeInTheDocument();
    const names = screen.getAllByTestId(/conn-card-/).map((n) => n.textContent);
    expect(names[0]).toMatch(/alpha/);
  });

  it('calls onQuickConnect with the clicked profile', async () => {
    invokeMock.mockResolvedValueOnce(profiles);
    const onQuickConnect = vi.fn();
    setup({ onQuickConnect });
    fireEvent.click(await screen.findByTestId('conn-card-a'));
    expect(onQuickConnect).toHaveBeenCalledWith(expect.objectContaining({ id: 'a' }));
  });

  it('marks a profile Connected when it is active', async () => {
    invokeMock.mockResolvedValueOnce(profiles);
    setup({ activeConnections: [{ profileId: 'a' }] });
    expect(await screen.findByText('Connected')).toBeInTheDocument();
  });

  it('fires onLoadSampleData from the empty state', async () => {
    invokeMock.mockResolvedValueOnce([]);
    const onLoadSampleData = vi.fn();
    setup({ onLoadSampleData });
    fireEvent.click(await screen.findByTestId('qs-load-sample'));
    expect(onLoadSampleData).toHaveBeenCalled();
  });

  it('shows platform-aware shortcut labels', async () => {
    const platform = vi.spyOn(window.navigator, 'platform', 'get').mockReturnValue('Win32');
    invokeMock.mockResolvedValueOnce([]);

    setup();

    expect(await screen.findByText('Ctrl F')).toBeInTheDocument();
    platform.mockRestore();
  });

  it('links to the full shortcuts reference', async () => {
    invokeMock.mockResolvedValueOnce([]);
    const onOpenShortcuts = vi.fn();
    setup({ onOpenShortcuts });
    fireEvent.click(await screen.findByTestId('qs-view-all-shortcuts'));
    expect(onOpenShortcuts).toHaveBeenCalled();
  });

  describe('tiles and list views', () => {
    const many: ConnectionProfile[] = [
      { id: 'a', name: 'alpha', uri: 'mongodb://a:27017' },
      { id: 'b', name: 'beta', uri: 'mongodb+srv://b.example.net/' },
      { id: 'c', name: 'gamma', uri: 'mongodb://c:27017' },
      { id: 'd', name: 'delta', uri: 'mongodb://d:27017' },
    ];
    // The manager's layout: folder Two before One, a custom order inside each.
    const manage = () => {
      localStorage.setItem('mqlens_folders', JSON.stringify([
        { id: 'f-2', name: 'Two', parentId: null },
        { id: 'f-1', name: 'One', parentId: null },
      ]));
      localStorage.setItem('mqlens_profile_folders', JSON.stringify({ a: 'f-1', c: 'f-1', b: 'f-2' }));
      localStorage.setItem('mqlens_connection_order', JSON.stringify(['c', 'a', 'b', 'd']));
    };
    const listIds = () =>
      within(screen.getByTestId('qs-connection-list')).getAllByTestId(/^qs-conn-row-/).map((n) => n.dataset.testid);

    it('starts in tiles and remembers the list across a remount', async () => {
      invokeMock.mockResolvedValue(many);
      const first = setup();
      await screen.findByTestId('conn-card-a');
      expect(screen.queryByTestId('qs-connection-list')).toBeNull();
      expect(screen.getByTestId('qs-view-tiles')).toHaveAttribute('aria-pressed', 'true');
      fireEvent.click(screen.getByTestId('qs-view-list'));
      expect(screen.getByTestId('qs-connection-list')).toBeInTheDocument();
      expect(screen.queryByTestId('conn-card-a')).toBeNull();
      first.unmount();
      setup();
      expect(await screen.findByTestId('qs-connection-list')).toBeInTheDocument();
    });

    it('falls back to tiles for an unknown stored view', async () => {
      localStorage.setItem('mqlens_quickstart_view', 'grid-of-doom');
      invokeMock.mockResolvedValue(many);
      setup();
      expect(await screen.findByTestId('conn-card-a')).toBeInTheDocument();
      expect(screen.queryByTestId('qs-connection-list')).toBeNull();
    });

    it('lists the manager’s folders and order, and connects on click', async () => {
      manage();
      localStorage.setItem('mqlens_quickstart_view', 'list');
      invokeMock.mockResolvedValue(many);
      const onQuickConnect = vi.fn().mockResolvedValue(undefined);
      setup({ onQuickConnect });
      await screen.findByTestId('qs-conn-row-c');
      const list = screen.getByTestId('qs-connection-list');
      expect(within(list).getAllByTestId(/^qs-folder-row-/).map((n) => n.textContent)).toEqual(['Two(1)', 'One(2)']);
      expect(listIds()).toEqual(['qs-conn-row-b', 'qs-conn-row-c', 'qs-conn-row-a', 'qs-conn-row-d']);
      fireEvent.click(screen.getByTestId('qs-conn-row-a'));
      expect(onQuickConnect).toHaveBeenCalledWith(expect.objectContaining({ id: 'a' }));
    });

    it('collapses a folder in the list for this view only', async () => {
      manage();
      localStorage.setItem('mqlens_quickstart_view', 'list');
      invokeMock.mockResolvedValue(many);
      setup();
      fireEvent.click(await screen.findByTestId('qs-folder-row-f-1'));
      expect(listIds()).toEqual(['qs-conn-row-b', 'qs-conn-row-d']);
      expect(localStorage.getItem('mqlens_profile_folders')).toContain('f-1');
    });

    it('offers no editing in the list: no drag, no context menu', async () => {
      manage();
      localStorage.setItem('mqlens_quickstart_view', 'list');
      invokeMock.mockResolvedValue(many);
      setup();
      const list = await screen.findByTestId('qs-connection-list');
      expect(list.querySelector('[draggable="true"]')).toBeNull();
      fireEvent.contextMenu(screen.getByTestId('qs-conn-row-a'));
      expect(screen.queryByRole('menu')).toBeNull();
    });

    it('disables an already-connected row', async () => {
      localStorage.setItem('mqlens_quickstart_view', 'list');
      invokeMock.mockResolvedValue(many);
      const onQuickConnect = vi.fn();
      setup({ activeConnections: [{ profileId: 'a' }], onQuickConnect });
      expect(await screen.findByTestId('qs-conn-btn-a')).toBeDisabled();
      expect(within(screen.getByTestId('qs-conn-row-a')).getByText('Connected')).toBeInTheDocument();
      fireEvent.click(screen.getByTestId('qs-conn-row-a'));
      expect(onQuickConnect).not.toHaveBeenCalled();
    });

    it('lays the list out with the Connection Manager’s columns', async () => {
      localStorage.setItem('mqlens_quickstart_view', 'list');
      localStorage.setItem('mqlens.lastConnected', JSON.stringify({ a: Date.UTC(2026, 11, 25, 12) }));
      invokeMock.mockResolvedValue([
        { id: 'a', name: 'alpha', uri: 'mongodb://bob:pw@a.example:27017/?authMechanism=SCRAM-SHA-256&tls=true' },
        { id: 'b', name: 'beta', uri: 'mongodb+srv://b.example.net/' },
      ]);
      setup();
      const list = await screen.findByTestId('qs-connection-list');
      expect(within(list).getAllByRole('columnheader').map((h) => h.textContent)).toEqual([
        'Name', 'Server', 'Security', 'Last connected',
      ]);
      const cells = (id: string) => within(screen.getByTestId(id)).getAllByRole('cell').map((c) => c.textContent);
      expect(cells('qs-conn-row-a').slice(1, 3)).toEqual(['a.example:27017', 'bob · SCRAM-SHA-256, TLS']);
      expect(cells('qs-conn-row-a')[3]).not.toBe('Never');
      expect(cells('qs-conn-row-b').slice(1)).toEqual(['b.example.net (SRV)', 'TLS', 'Never']);
      expect(list.textContent).not.toContain('pw');
    });

    it('connects from the keyboard', async () => {
      localStorage.setItem('mqlens_quickstart_view', 'list');
      invokeMock.mockResolvedValue(many);
      const onQuickConnect = vi.fn().mockResolvedValue(undefined);
      setup({ onQuickConnect });
      // A native button in the Name cell: Enter and Space press it, and the
      // row itself keeps its table semantics.
      const button = await screen.findByTestId('qs-conn-btn-c');
      expect(button.tagName).toBe('BUTTON');
      expect(screen.getByTestId('qs-conn-row-c')).not.toHaveAttribute('role');
      button.focus();
      expect(button).toHaveFocus();
      fireEvent.click(button);
      expect(onQuickConnect).toHaveBeenCalledTimes(1);
      expect(onQuickConnect).toHaveBeenCalledWith(expect.objectContaining({ id: 'c' }));
    });

    it('toggles a folder from its button, which reports whether it is open', async () => {
      manage();
      localStorage.setItem('mqlens_quickstart_view', 'list');
      invokeMock.mockResolvedValue(many);
      setup();
      const button = await screen.findByTestId('qs-folder-btn-f-1');
      expect(screen.getByTestId('qs-folder-row-f-1')).not.toHaveAttribute('role');
      expect(button).toHaveAttribute('aria-expanded', 'true');
      fireEvent.click(button);
      expect(button).toHaveAttribute('aria-expanded', 'false');
      expect(listIds()).toEqual(['qs-conn-row-b', 'qs-conn-row-d']);
    });

    it('shows tiles in the same sequence as the list', async () => {
      manage();
      invokeMock.mockResolvedValue(many);
      setup();
      await screen.findByTestId('conn-card-a');
      expect(screen.getAllByTestId(/^conn-card-/).map((n) => n.dataset.testid)).toEqual([
        'conn-card-b', 'conn-card-c', 'conn-card-a', 'conn-card-d',
      ]);
    });

    it('follows a reorder made in another window', async () => {
      invokeMock.mockResolvedValue(many);
      setup();
      await screen.findByTestId('conn-card-a');
      act(() => {
        localStorage.setItem('mqlens_connection_order', JSON.stringify(['d', 'c', 'b', 'a']));
        window.dispatchEvent(new StorageEvent('storage', { key: 'mqlens_connection_order' }));
      });
      expect(screen.getAllByTestId(/^conn-card-/).map((n) => n.dataset.testid)).toEqual([
        'conn-card-d', 'conn-card-c', 'conn-card-b', 'conn-card-a',
      ]);
    });
  });
});
