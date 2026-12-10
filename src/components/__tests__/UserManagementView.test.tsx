import React from 'react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { screen, fireEvent, waitFor, within } from '@testing-library/react';
import { renderWithProviders } from '../../test/render-with-providers';
import { UserManagementView } from '../UserManagementView';

const mockInvoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: any[]) => mockInvoke(...args),
}));

const mockConfirm = vi.fn();
vi.mock('../dialogs/DialogProvider', () => ({
  useDialogs: () => ({ toast: vi.fn(), confirm: mockConfirm, prompt: vi.fn(), choose: vi.fn() }),
}));

const users = [
  {
    user: 'admin',
    db: 'admin',
    roles: [{ role: 'root', db: 'admin' }],
    mechanisms: ['SCRAM-SHA-256'],
  },
  {
    user: 'app_user',
    db: 'sales_db',
    roles: [{ role: 'readWrite', db: 'sales_db' }],
    mechanisms: ['SCRAM-SHA-256'],
  },
];

const roles = [
  { role: 'read', db: 'admin', isBuiltin: true },
  { role: 'readWrite', db: 'admin', isBuiltin: true },
];

// Default backend behavior; individual tests override per command.
const defaultInvoke = (cmd: string) => {
  switch (cmd) {
    case 'list_users':
      return Promise.resolve(users);
    case 'list_databases':
      return Promise.resolve(['admin', 'sales_db']);
    case 'list_roles':
      return Promise.resolve(roles);
    default:
      return Promise.resolve(undefined);
  }
};

describe('UserManagementView (user & role management)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockInvoke.mockImplementation(defaultInvoke);
  });

  const renderView = (props: React.ComponentProps<typeof UserManagementView>) =>
    renderWithProviders(<UserManagementView {...props} />);

  const selectScope = async (database: string) => {
    fireEvent.click(screen.getByTestId('user-db-scope'));
    fireEvent.click(await screen.findByRole('option', { name: database }));
  };

  const selectAuthDb = async (database: string) => {
    fireEvent.click(screen.getByTestId('user-authdb-input'));
    fireEvent.click(await screen.findByRole('option', { name: database }));
  };

  it('lists users as a tree and expands a user to show its roles', async () => {
    renderView({ connectionId: 'c1' });

    const adminRow = await screen.findByTestId('user-row-admin.admin');
    expect(screen.getByText('app_user')).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith('list_users', { id: 'c1', database: null });

    // Roles are children of the user node, shown on expand.
    expect(screen.queryByText('root@admin')).not.toBeInTheDocument();
    fireEvent.click(adminRow);
    expect(screen.getByText('root@admin')).toBeInTheDocument();
    fireEvent.click(adminRow);
    expect(screen.queryByText('root@admin')).not.toBeInTheDocument();
  });

  it('filters to one database via the scope selector', async () => {
    renderView({ connectionId: 'c1' });
    await screen.findByTestId('user-row-admin.admin');

    mockInvoke.mockImplementation((cmd: string, args: any) =>
      cmd === 'list_users' && args?.database === 'sales_db'
        ? Promise.resolve([users[1]])
        : defaultInvoke(cmd)
    );
    await selectScope('sales_db');

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('list_users', { id: 'c1', database: 'sales_db' })
    );
    expect(await screen.findByText('app_user')).toBeInTheDocument();
    expect(screen.queryByTestId('user-row-admin.admin')).not.toBeInTheDocument();
  });

  it('falls back to per-database listing when forAllDBs is unauthorized', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_users' && args?.database === null) {
        return Promise.reject('not authorized on admin');
      }
      if (cmd === 'list_users') {
        return Promise.resolve(users.filter((u) => u.db === args.database));
      }
      return defaultInvoke(cmd);
    });
    renderView({ connectionId: 'c1' });

    expect(await screen.findByText('app_user')).toBeInTheDocument();
    expect(screen.getByText(/Not authorized to list users across all databases/)).toBeInTheDocument();
  });

  it('creates a user through the editor modal', async () => {
    renderView({ connectionId: 'c1' });
    await screen.findByTestId('user-row-admin.admin');

    fireEvent.click(screen.getByTestId('create-user-btn'));
    fireEvent.change(screen.getByTestId('user-name-input'), { target: { value: 'bob' } });
    await selectAuthDb('sales_db');
    fireEvent.change(screen.getByTestId('user-password-input'), { target: { value: 'secret' } });
    fireEvent.click(screen.getByTestId('save-user-btn'));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('create_user', {
        id: 'c1',
        database: 'sales_db',
        username: 'bob',
        password: 'secret',
        roles: [],
      })
    );
  });

  it('opens scoped to a database when the database prop is set', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) =>
      cmd === 'list_users' && args?.database === 'sales_db'
        ? Promise.resolve([users[1]])
        : defaultInvoke(cmd)
    );
    renderView({ connectionId: 'c1', database: 'sales_db' });

    expect(await screen.findByText('app_user')).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith('list_users', { id: 'c1', database: 'sales_db' });
    expect(mockInvoke).not.toHaveBeenCalledWith('list_users', { id: 'c1', database: null });
  });

  it('keeps the editor modal open on overlay click, closes via the X button', async () => {
    renderView({ connectionId: 'c1' });
    await screen.findByTestId('user-row-admin.admin');

    fireEvent.click(screen.getByTestId('create-user-btn'));
    const overlay = screen.getByTestId('user-editor-modal');

    fireEvent.click(overlay);
    expect(screen.getByTestId('user-editor-modal')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('close-user-editor'));
    expect(screen.queryByTestId('user-editor-modal')).not.toBeInTheDocument();
  });

  it('offers role and database dropdowns populated from the backend', async () => {
    renderView({ connectionId: 'c1' });
    await screen.findByTestId('user-row-admin.admin');

    fireEvent.click(screen.getByTestId('create-user-btn'));
    fireEvent.click(screen.getByTestId('add-role-btn'));

    fireEvent.click(await screen.findByTestId('role-select-0'));
    expect(await screen.findByRole('option', { name: 'read' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: 'readWrite' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('option', { name: 'readWrite' }));

    fireEvent.click(screen.getByTestId('role-db-select-0'));
    expect(await screen.findByRole('option', { name: 'admin' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: 'sales_db' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('option', { name: 'sales_db' }));
    fireEvent.change(screen.getByTestId('user-name-input'), { target: { value: 'bob' } });
    fireEvent.change(screen.getByTestId('user-password-input'), { target: { value: 'secret' } });
    fireEvent.click(screen.getByTestId('save-user-btn'));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('create_user', {
        id: 'c1',
        database: 'admin',
        username: 'bob',
        password: 'secret',
        roles: [{ role: 'readWrite', db: 'sales_db' }],
      })
    );
  });

  it('rejects saving when a granted role row has no role selected', async () => {
    renderView({ connectionId: 'c1' });
    await screen.findByTestId('user-row-admin.admin');

    fireEvent.click(screen.getByTestId('create-user-btn'));
    fireEvent.change(screen.getByTestId('user-name-input'), { target: { value: 'bob' } });
    fireEvent.change(screen.getByTestId('user-password-input'), { target: { value: 'secret' } });
    fireEvent.click(screen.getByTestId('add-role-btn'));
    // Role left at "Select role…" → save must be blocked with an error.
    fireEvent.click(screen.getByTestId('save-user-btn'));

    expect(await screen.findByText(/Select a role and a database for every granted role/)).toBeInTheDocument();
    expect(mockInvoke).not.toHaveBeenCalledWith('create_user', expect.anything());
    expect(screen.getByTestId('user-editor-modal')).toBeInTheDocument();
  });

  it('grants and revokes roles in the editor', async () => {
    renderView({ connectionId: 'c1' });
    await screen.findByTestId('user-row-admin.admin');

    fireEvent.click(screen.getByTestId('create-user-btn'));
    fireEvent.click(screen.getByTestId('add-role-btn'));
    expect(screen.getByTestId('role-row-0')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('revoke-role-0'));
    expect(screen.queryByTestId('role-row-0')).not.toBeInTheDocument();
  });

  it('drops a user via right click after confirmation', async () => {
    mockConfirm.mockResolvedValue(true);
    renderView({ connectionId: 'c1' });
    const row = await screen.findByTestId('user-row-sales_db.app_user');

    fireEvent.contextMenu(row);
    fireEvent.click(await screen.findByText('Drop User'));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('drop_user', {
        id: 'c1',
        database: 'sales_db',
        username: 'app_user',
      })
    );
  });

  it('does not drop when confirmation is declined', async () => {
    mockConfirm.mockResolvedValue(false);
    renderView({ connectionId: 'c1' });
    const row = await screen.findByTestId('user-row-sales_db.app_user');

    fireEvent.contextMenu(row);
    fireEvent.click(await screen.findByText('Drop User'));

    await waitFor(() => expect(mockConfirm).toHaveBeenCalled());
    expect(mockInvoke).not.toHaveBeenCalledWith('drop_user', expect.anything());
  });

  it('opens the editor via right click → Edit User', async () => {
    renderView({ connectionId: 'c1' });
    const row = await screen.findByTestId('user-row-sales_db.app_user');

    fireEvent.contextMenu(row);
    fireEvent.click(await screen.findByText('Edit User'));

    expect(screen.getByTestId('user-editor-modal')).toBeInTheDocument();
    expect((screen.getByTestId('user-name-input') as HTMLInputElement).value).toBe('app_user');
  });

  it('offers Create User on empty-space right click', async () => {
    renderView({ connectionId: 'c1' });
    await screen.findByTestId('user-row-admin.admin');

    fireEvent.contextMenu(screen.getByText('User'));
    const ctxMenu = await screen.findByTestId('context-menu');
    expect(within(ctxMenu).queryByText('Edit User')).not.toBeInTheDocument();
    fireEvent.click(within(ctxMenu).getByText('Create User'));

    expect(screen.getByTestId('user-editor-modal')).toBeInTheDocument();
    expect((screen.getByTestId('user-name-input') as HTMLInputElement).value).toBe('');
  });

  it('shows an error state when listing fails entirely', async () => {
    mockInvoke.mockImplementation((cmd: string) =>
      cmd === 'list_users' || cmd === 'list_databases'
        ? Promise.reject('connection lost')
        : defaultInvoke(cmd)
    );
    renderView({ connectionId: 'c1' });
    expect(await screen.findByText(/connection lost/)).toBeInTheDocument();
  });
});

describe('UserManagementView: user changes a server connection cannot make', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockInvoke.mockImplementation(defaultInvoke);
  });

  it('disables create, edit and drop when they are blocked', async () => {
    renderWithProviders(
      <UserManagementView connectionId="c1" blockedCommands={['create_user', 'update_user', 'drop_user']} />,
    );
    const row = await screen.findByTestId('user-row-sales_db.app_user');
    expect(screen.getByTestId('create-user-btn')).toBeDisabled();

    fireEvent.contextMenu(row);
    fireEvent.click(await screen.findByText('Drop User'));
    await new Promise((r) => setTimeout(r, 20));
    expect(mockConfirm).not.toHaveBeenCalled();
    expect(mockInvoke).not.toHaveBeenCalledWith('drop_user', expect.anything());
  });
});

describe('UserManagementView: roles of a user', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockInvoke.mockImplementation((cmd: string, args: any) =>
      cmd === 'list_roles'
        ? Promise.resolve([
            { role: 'read', db: args.database, isBuiltin: true },
            { role: 'reportReader', db: args.database, isBuiltin: false },
          ])
        : defaultInvoke(cmd)
    );
  });

  it('filters users by a role they hold', async () => {
    renderWithProviders(<UserManagementView connectionId='c1' />);
    await screen.findByTestId('user-row-admin.admin');

    fireEvent.click(screen.getByTestId('user-role-filter'));
    fireEvent.click(await screen.findByRole('option', { name: 'readWrite@sales_db' }));

    expect(screen.getByTestId('user-row-sales_db.app_user')).toBeInTheDocument();
    expect(screen.queryByTestId('user-row-admin.admin')).not.toBeInTheDocument();
  });

  it('grants a built-in or custom role of the chosen database, keeping the others', async () => {
    renderWithProviders(<UserManagementView connectionId='c1' />);
    fireEvent.click(await screen.findByTestId('user-row-sales_db.app_user'));
    fireEvent.click(screen.getByTestId('grant-role-sales_db.app_user'));

    const dialog = await screen.findByTestId('grant-role-dialog');
    fireEvent.click(within(dialog).getByTestId('grant-role-select'));
    // The custom role is offered alongside the built-in ones, and marked.
    expect(await screen.findByRole('option', { name: 'read' })).toBeInTheDocument();
    fireEvent.click(await screen.findByRole('option', { name: 'reportReader (custom)' }));
    fireEvent.click(within(dialog).getByTestId('grant-role-confirm'));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('grant_roles', {
        id: 'c1',
        database: 'sales_db',
        username: 'app_user',
        roles: [{ role: 'reportReader', db: 'sales_db' }],
      })
    );
    expect(mockInvoke).not.toHaveBeenCalledWith('update_user', expect.anything());
    await waitFor(() => expect(screen.queryByTestId('grant-role-dialog')).not.toBeInTheDocument());
  });

  it('shows why a grant failed and keeps the dialog open', async () => {
    mockInvoke.mockImplementation((cmd: string) =>
      cmd === 'grant_roles' ? Promise.reject('Could not find role: nope@sales_db') : defaultInvoke(cmd)
    );
    renderWithProviders(<UserManagementView connectionId='c1' />);
    fireEvent.click(await screen.findByTestId('user-row-sales_db.app_user'));
    fireEvent.click(screen.getByTestId('grant-role-sales_db.app_user'));
    const dialog = await screen.findByTestId('grant-role-dialog');
    fireEvent.click(within(dialog).getByTestId('grant-role-confirm'));
    expect(await within(dialog).findByText(/Choose a role/)).toBeInTheDocument();
    expect(mockInvoke).not.toHaveBeenCalledWith('grant_roles', expect.anything());

    fireEvent.click(within(dialog).getByTestId('grant-role-select'));
    fireEvent.click(await screen.findByRole('option', { name: 'readWrite' }));
    fireEvent.click(within(dialog).getByTestId('grant-role-confirm'));
    expect(await within(dialog).findByText(/Could not find role/)).toBeInTheDocument();
  });

  // Choices of the previous database must not be offered for the new one.
  it('grant offers only the roles of the current database, and says when they could not be read', async () => {
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_roles' && args.database === 'admin') return Promise.reject('not authorized on admin');
      if (cmd === 'list_roles') return Promise.resolve([{ role: 'reportReader', db: args.database, isBuiltin: false }]);
      return defaultInvoke(cmd);
    });
    renderWithProviders(<UserManagementView connectionId="c1" />);
    fireEvent.click(await screen.findByTestId('user-row-sales_db.app_user'));
    fireEvent.click(screen.getByTestId('grant-role-sales_db.app_user'));
    const dialog = await screen.findByTestId('grant-role-dialog');
    await waitFor(() => expect(within(dialog).getByTestId('grant-role-select')).not.toBeDisabled());

    fireEvent.click(within(dialog).getByTestId('grant-role-db-select'));
    fireEvent.click(await screen.findByRole('option', { name: 'admin' }));
    expect(await within(dialog).findByText(/not authorized on admin/)).toBeInTheDocument();
    expect(within(dialog).getByTestId('grant-role-select')).toBeDisabled();
    fireEvent.click(within(dialog).getByTestId('grant-role-confirm'));
    expect(mockInvoke).not.toHaveBeenCalledWith('grant_roles', expect.anything());
  });

  it('closes the grant dialog on Escape without granting', async () => {
    renderWithProviders(<UserManagementView connectionId="c1" />);
    fireEvent.click(await screen.findByTestId('user-row-sales_db.app_user'));
    fireEvent.click(screen.getByTestId('grant-role-sales_db.app_user'));
    await screen.findByTestId('grant-role-dialog');
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByTestId('grant-role-dialog')).not.toBeInTheDocument());
    expect(mockInvoke).not.toHaveBeenCalledWith('grant_roles', expect.anything());
  });

  it('revokes one role only after the user confirms', async () => {
    renderWithProviders(<UserManagementView connectionId='c1' />);
    fireEvent.click(await screen.findByTestId('user-row-sales_db.app_user'));

    mockConfirm.mockResolvedValueOnce(false);
    fireEvent.click(screen.getByTestId('revoke-role-sales_db.app_user-0'));
    await waitFor(() => expect(mockConfirm).toHaveBeenCalledTimes(1));
    expect(mockInvoke).not.toHaveBeenCalledWith('revoke_roles', expect.anything());

    mockConfirm.mockResolvedValueOnce(true);
    fireEvent.click(screen.getByTestId('revoke-role-sales_db.app_user-0'));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('revoke_roles', {
        id: 'c1',
        database: 'sales_db',
        username: 'app_user',
        roles: [{ role: 'readWrite', db: 'sales_db' }],
      })
    );
  });

  it('disables grant and revoke where the connection cannot run them', async () => {
    renderWithProviders(
      <UserManagementView connectionId='c1' blockedCommands={['grant_roles', 'revoke_roles']} />
    );
    fireEvent.click(await screen.findByTestId('user-row-sales_db.app_user'));
    expect(screen.getByTestId('grant-role-sales_db.app_user')).toBeDisabled();
    expect(screen.getByTestId('revoke-role-sales_db.app_user-0')).toBeDisabled();
  });

  it('switches to the database roles', async () => {
    mockInvoke.mockImplementation((cmd: string) =>
      cmd === 'list_custom_roles' ? Promise.resolve([]) : defaultInvoke(cmd)
    );
    renderWithProviders(<UserManagementView connectionId='c1' database='sales_db' />);
    await screen.findByTestId('user-row-sales_db.app_user');
    fireEvent.click(screen.getByTestId('user-view-roles'));
    expect(await screen.findByTestId('roles-view')).toBeInTheDocument();
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('list_custom_roles', { id: 'c1', database: 'sales_db' })
    );
    fireEvent.click(screen.getByTestId('user-view-users'));
    expect(await screen.findByTestId('users-tree')).toBeInTheDocument();
  });
});
