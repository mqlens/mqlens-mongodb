import { describe, it, expect, vi, beforeEach } from 'vitest';
import { screen, fireEvent, waitFor, within } from '@testing-library/react';
import { renderWithProviders } from '../../test/render-with-providers';
import { RolesView } from '../RolesView';

const mockInvoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: any[]) => mockInvoke(...args),
}));

const mockConfirm = vi.fn();
const mockToast = vi.fn();
vi.mock('../dialogs/DialogProvider', () => ({
  useDialogs: () => ({ toast: mockToast, confirm: mockConfirm, prompt: vi.fn(), choose: vi.fn() }),
}));

const auditor = {
  role: 'auditor',
  db: 'sales_db',
  privileges: [
    { resource: { db: 'sales_db', collection: 'orders' }, actions: ['find', 'listIndexes'] },
    { resource: { anyResource: true }, actions: ['anyAction'] },
  ],
  roles: [{ role: 'read', db: 'sales_db' }],
};

const defaultInvoke = (cmd: string, args?: any) => {
  switch (cmd) {
    case 'list_custom_roles':
      return Promise.resolve(args.database === 'sales_db' ? [auditor] : []);
    case 'list_roles':
      return Promise.resolve([
        { role: 'read', db: args.database, isBuiltin: true },
        { role: 'readWrite', db: args.database, isBuiltin: true },
      ]);
    default:
      return Promise.resolve(undefined);
  }
};

const renderView = (props: Partial<React.ComponentProps<typeof RolesView>> = {}) =>
  renderWithProviders(
    <RolesView connectionId="c1" databases={['admin', 'sales_db']} database="sales_db" {...props} />
  );

describe('RolesView (custom roles of a database)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockInvoke.mockImplementation(defaultInvoke);
  });

  it('lists the custom roles with their privileges and inherited roles', async () => {
    renderView();
    const row = await screen.findByTestId('custom-role-auditor');
    expect(within(row).getByText('sales_db.orders: find, listIndexes')).toBeInTheDocument();
    expect(within(row).getByText('{"anyResource":true}: anyAction')).toBeInTheDocument();
    expect(within(row).getByText('read@sales_db')).toBeInTheDocument();
  });

  it('says when a database has no custom roles, and when they could not be read', async () => {
    renderView({ database: 'admin' });
    expect(await screen.findByText('No custom roles in admin.')).toBeInTheDocument();

    mockInvoke.mockImplementation((cmd: string, args: any) =>
      cmd === 'list_custom_roles' ? Promise.reject('not authorized on admin') : defaultInvoke(cmd, args)
    );
    fireEvent.click(screen.getByTestId('refresh-roles-btn'));
    expect(await screen.findByText('not authorized on admin')).toBeInTheDocument();
  });

  it('creates a role from collection and cluster privileges and an inherited role', async () => {
    renderView();
    await screen.findByTestId('custom-role-auditor');
    fireEvent.click(screen.getByTestId('create-role-btn'));
    const editor = await screen.findByTestId('role-editor-modal');

    fireEvent.change(within(editor).getByTestId('role-name-input'), { target: { value: 'orderWriter' } });
    fireEvent.click(within(editor).getByTestId('add-privilege-btn'));
    fireEvent.change(within(editor).getByTestId('privilege-collection-0'), { target: { value: 'orders' } });
    fireEvent.change(within(editor).getByTestId('privilege-actions-0'), { target: { value: 'find, insert' } });

    fireEvent.click(within(editor).getByTestId('add-privilege-btn'));
    fireEvent.click(within(editor).getByTestId('privilege-kind-1'));
    fireEvent.click(await screen.findByRole('option', { name: 'Cluster' }));
    fireEvent.change(within(editor).getByTestId('privilege-actions-1'), { target: { value: 'serverStatus' } });

    fireEvent.click(within(editor).getByTestId('add-inherited-role-btn'));
    fireEvent.click(within(editor).getByTestId('inherited-role-select-0'));
    fireEvent.click(await screen.findByRole('option', { name: 'readWrite' }));

    fireEvent.click(within(editor).getByTestId('save-role-btn'));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('create_role', {
        id: 'c1',
        database: 'sales_db',
        role: 'orderWriter',
        privileges: [
          { resource: { db: 'sales_db', collection: 'orders' }, actions: ['find', 'insert'] },
          { resource: { cluster: true }, actions: ['serverStatus'] },
        ],
        roles: [{ role: 'readWrite', db: 'sales_db' }],
      })
    );
    await waitFor(() => expect(screen.queryByTestId('role-editor-modal')).not.toBeInTheDocument());
  });

  // updateRole replaces every privilege: one the editor cannot model must go
  // back exactly as it came, or saving would silently drop it.
  it('edits a role and sends back a privilege it cannot edit untouched', async () => {
    renderView();
    fireEvent.click(await screen.findByTestId('edit-role-auditor'));
    const editor = await screen.findByTestId('role-editor-modal');
    expect(within(editor).getByTestId('role-name-input')).toBeDisabled();
    expect(within(editor).getByText('{"anyResource":true}')).toBeInTheDocument();

    fireEvent.change(within(editor).getByTestId('privilege-actions-0'), { target: { value: 'find' } });
    fireEvent.click(within(editor).getByTestId('remove-inherited-role-0'));
    fireEvent.click(within(editor).getByTestId('save-role-btn'));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('update_role', {
        id: 'c1',
        database: 'sales_db',
        role: 'auditor',
        privileges: [
          { resource: { db: 'sales_db', collection: 'orders' }, actions: ['find'] },
          { resource: { anyResource: true }, actions: ['anyAction'] },
        ],
        roles: [],
      })
    );
  });

  it('shows why a save failed and keeps the editor open', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) =>
      cmd === 'update_role' ? Promise.reject('Every privilege needs at least one action') : defaultInvoke(cmd, args)
    );
    renderView();
    fireEvent.click(await screen.findByTestId('edit-role-auditor'));
    const editor = await screen.findByTestId('role-editor-modal');
    fireEvent.click(within(editor).getByTestId('remove-privilege-1'));
    fireEvent.click(within(editor).getByTestId('save-role-btn'));
    expect(await within(editor).findByText('Every privilege needs at least one action')).toBeInTheDocument();
    fireEvent.click(within(editor).getByTestId('close-role-editor'));
    expect(screen.queryByTestId('role-editor-modal')).not.toBeInTheDocument();
  });

  it('closes the editor on Escape without saving', async () => {
    renderView();
    fireEvent.click(await screen.findByTestId('edit-role-auditor'));
    await screen.findByTestId('role-editor-modal');
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByTestId('role-editor-modal')).not.toBeInTheDocument());
    expect(mockInvoke).not.toHaveBeenCalledWith('update_role', expect.anything());
  });

  // A role can inherit a custom role of another database: the picker lists
  // the roles of the database chosen on that row.
  it('offers the roles of the database chosen for an inherited role', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) =>
      cmd === 'list_roles' && args.database === 'admin'
        ? Promise.resolve([{ role: 'opsAuditor', db: 'admin', isBuiltin: false }])
        : defaultInvoke(cmd, args)
    );
    renderView();
    await screen.findByTestId('custom-role-auditor');
    fireEvent.click(screen.getByTestId('create-role-btn'));
    const editor = await screen.findByTestId('role-editor-modal');
    fireEvent.change(within(editor).getByTestId('role-name-input'), { target: { value: 'r' } });
    fireEvent.click(within(editor).getByTestId('add-inherited-role-btn'));
    fireEvent.click(within(editor).getByTestId('inherited-role-db-0'));
    fireEvent.click(await screen.findByRole('option', { name: 'admin' }));
    fireEvent.click(within(editor).getByTestId('inherited-role-select-0'));
    fireEvent.click(await screen.findByRole('option', { name: 'opsAuditor' }));
    fireEvent.click(within(editor).getByTestId('save-role-btn'));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('create_role', expect.objectContaining({
        roles: [{ role: 'opsAuditor', db: 'admin' }],
      }))
    );
  });

  // Whitespace in a collection name is part of the name: saving must not move
  // the privilege to another collection, or to all of them.
  it('saves collection names exactly as they are', async () => {
    const spaced = { ...auditor, privileges: [{ resource: { db: 'sales_db', collection: ' orders ' }, actions: ['find'] }] };
    mockInvoke.mockImplementation((cmd: string, args: any) =>
      cmd === 'list_custom_roles' ? Promise.resolve([spaced]) : defaultInvoke(cmd, args)
    );
    renderView();
    fireEvent.click(await screen.findByTestId('edit-role-auditor'));
    const editor = await screen.findByTestId('role-editor-modal');
    fireEvent.click(within(editor).getByTestId('save-role-btn'));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('update_role', expect.objectContaining({
        privileges: [{ resource: { db: 'sales_db', collection: ' orders ' }, actions: ['find'] }],
      }))
    );
  });

  it('updates the role it opened, its name untouched', async () => {
    const spaced = { ...auditor, role: ' auditor' };
    mockInvoke.mockImplementation((cmd: string, args: any) =>
      cmd === 'list_custom_roles' ? Promise.resolve([spaced]) : defaultInvoke(cmd, args)
    );
    renderView();
    fireEvent.click(await screen.findByTestId('edit-role- auditor'));
    const editor = await screen.findByTestId('role-editor-modal');
    fireEvent.click(within(editor).getByTestId('save-role-btn'));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('update_role', expect.objectContaining({ role: ' auditor' }))
    );
  });

  // Role choices are cached per database name; a name like "constructor"
  // must not read an inherited property of the cache.
  it('opens a role that inherits from a database named like an object property', async () => {
    const odd = { ...auditor, roles: [{ role: 'read', db: 'constructor' }] };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_custom_roles') return Promise.resolve([odd]);
      if (cmd === 'list_roles') return new Promise(() => {});
      return defaultInvoke(cmd, args);
    });
    renderView();
    fireEvent.click(await screen.findByTestId('edit-role-auditor'));
    const editor = await screen.findByTestId('role-editor-modal');
    expect(within(editor).getByTestId('inherited-role-select-0')).toHaveTextContent('read');
  });

  it('ignores the reply for a database no longer selected', async () => {
    let releaseSales: (roles: unknown) => void = () => {};
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_custom_roles' && args.database === 'sales_db') {
        return new Promise((resolve) => { releaseSales = resolve; });
      }
      return defaultInvoke(cmd, args);
    });
    renderView();
    fireEvent.click(screen.getByTestId('roles-db-select'));
    fireEvent.click(await screen.findByRole('option', { name: 'admin' }));
    expect(await screen.findByText('No custom roles in admin.')).toBeInTheDocument();

    releaseSales([auditor]);
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByTestId('custom-role-auditor')).not.toBeInTheDocument();
    expect(screen.getByText('No custom roles in admin.')).toBeInTheDocument();
  });

  it('drops a role only after the user confirms', async () => {
    renderView();
    await screen.findByTestId('custom-role-auditor');

    mockConfirm.mockResolvedValueOnce(false);
    fireEvent.click(screen.getByTestId('drop-role-auditor'));
    await waitFor(() => expect(mockConfirm).toHaveBeenCalledTimes(1));
    expect(mockInvoke).not.toHaveBeenCalledWith('drop_role', expect.anything());

    mockConfirm.mockResolvedValueOnce(true);
    fireEvent.click(screen.getByTestId('drop-role-auditor'));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('drop_role', { id: 'c1', database: 'sales_db', role: 'auditor' })
    );
  });

  it('lists the roles of the database picked', async () => {
    renderView();
    await screen.findByTestId('custom-role-auditor');
    fireEvent.click(screen.getByTestId('roles-db-select'));
    fireEvent.click(await screen.findByRole('option', { name: 'admin' }));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('list_custom_roles', { id: 'c1', database: 'admin' })
    );
  });

  it('on a connection that cannot run them, says so and reads nothing', async () => {
    renderView({ blockedCommands: ['list_custom_roles', 'create_role', 'update_role', 'drop_role'] });
    expect(await screen.findByText(/not available on MQLens Server connections/)).toBeInTheDocument();
    expect(mockInvoke).not.toHaveBeenCalledWith('list_custom_roles', expect.anything());
    expect(screen.getByTestId('create-role-btn')).toBeDisabled();
  });
});
