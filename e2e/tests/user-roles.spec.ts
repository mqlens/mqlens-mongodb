import type { Locator, Page } from '@playwright/test';
import { test, expect, type App } from '../fixtures';
import type { CustomRoleSeed } from '../harness/seed';
import { callFrom, connectStaging, dismissHoverCards } from '../helpers';

// Granting and revoking a user's roles, filtering users by role, and a
// database's custom roles (create, edit, drop).

const sidebar = (page: Page) => page.getByRole('complementary');
const users = (page: Page) => page.getByTestId('user-management-view');
const toast = (page: Page, text: string | RegExp) => page.getByTestId('dialog-toast').filter({ hasText: text });

/** Pick an option from a Radix select, which lists its options in a portal. */
async function choose(page: Page, trigger: Locator, option: string | RegExp): Promise<void> {
  await trigger.click();
  await page.getByRole('option', { name: option }).click();
}

const AUDITOR: CustomRoleSeed = {
  role: 'auditor',
  db: 'sales_db',
  privileges: [
    { resource: { db: 'sales_db', collection: 'orders' }, actions: ['find'] },
    // A resource the editor does not model: it must survive an edit.
    { resource: { anyResource: true }, actions: ['anyAction'] },
  ],
  roles: [{ role: 'read', db: 'sales_db' }],
};

/** Open the Users tab of sales_db on Staging, which holds the auditor role. */
async function openUsers(app: App, page: Page, profile = {}): Promise<void> {
  await connectStaging(app, page, { customRoles: [AUDITOR] }, profile);
  await sidebar(page).getByRole('button', { name: 'Database sales_db' }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Manage Users', exact: true }).click();
  await dismissHoverCards(page);
  await expect(users(page).getByTestId('user-row-sales_db.app_user')).toBeVisible();
}

test.describe('Roles of a user', () => {
  test('grants a custom role, filters users by it, and revokes it', async ({ app, page }) => {
    await openUsers(app, page);
    await users(page).getByTestId('user-row-sales_db.app_user').click();
    await users(page).getByTestId('grant-role-sales_db.app_user').click();
    const grant = page.getByTestId('grant-role-dialog');

    // Nothing is sent until a role is chosen; another database lists its own roles.
    await grant.getByTestId('grant-role-confirm').click();
    await expect(grant).toContainText('Choose a role to grant');
    // Roles that could not be read are said so, and none can be picked.
    await app.failNext('list_roles', 'not authorized on user_analytics to execute command { rolesInfo: 1 }');
    await choose(page, grant.getByTestId('grant-role-db-select'), 'user_analytics');
    await expect(grant).toContainText('not authorized on user_analytics');
    await expect(grant.getByTestId('grant-role-select')).toBeDisabled();
    await choose(page, grant.getByTestId('grant-role-db-select'), 'admin');
    await choose(page, grant.getByTestId('grant-role-select'), 'readAnyDatabase');
    await choose(page, grant.getByTestId('grant-role-db-select'), 'sales_db');
    await choose(page, grant.getByTestId('grant-role-select'), 'auditor (custom)');

    await app.failNext('grant_roles', 'not authorized on sales_db to execute command { grantRolesToUser: "app_user" }');
    await grant.getByTestId('grant-role-confirm').click();
    await expect(grant).toContainText('not authorized on sales_db');

    const granted = await callFrom(app, 'grant_roles', () => grant.getByTestId('grant-role-confirm').click());
    expect(granted).toMatchObject({ database: 'sales_db', username: 'app_user', roles: [{ role: 'auditor', db: 'sales_db' }] });
    await expect(grant).toHaveCount(0);
    await expect(toast(page, 'Granted auditor@sales_db to app_user')).toBeVisible();
    // The row stays open, now with the new role.
    await expect(users(page)).toContainText('auditor@sales_db');

    // Only the users holding the role are listed.
    await choose(page, users(page).getByTestId('user-role-filter'), 'auditor@sales_db');
    await expect(users(page).getByTestId('user-row-sales_db.analyst')).toHaveCount(0);
    await expect(users(page).getByTestId('user-row-sales_db.app_user')).toBeVisible();

    // A revoke asks first, and can be called off.
    const revoke = users(page).getByTestId('revoke-role-sales_db.app_user-1');
    await revoke.click();
    await page.getByTestId('dialog-cancel').click();
    expect(await app.calls('revoke_roles')).toHaveLength(0);

    await revoke.click();
    await app.failNext('revoke_roles', 'role auditor is in use');
    await page.getByTestId('dialog-confirm').click();
    await expect(toast(page, 'Failed to revoke role: role auditor is in use')).toBeVisible();

    await revoke.click();
    const revoked = await callFrom(app, 'revoke_roles', () => page.getByTestId('dialog-confirm').click());
    expect(revoked).toMatchObject({ username: 'app_user', roles: [{ role: 'auditor', db: 'sales_db' }] });
    await expect(users(page)).toContainText('No users hold auditor@sales_db.');
  });

  test('a read-only connection refuses a grant', async ({ app, page }) => {
    await openUsers(app, page, { connection_mode: 'read_only' });
    await users(page).getByTestId('user-row-sales_db.analyst').click();
    await users(page).getByTestId('grant-role-sales_db.analyst').click();
    const grant = page.getByTestId('grant-role-dialog');
    await choose(page, grant.getByTestId('grant-role-select'), 'readWrite');
    await grant.getByTestId('grant-role-confirm').click();
    await expect(grant).toContainText('read-only');
    await grant.getByTestId('grant-role-cancel').click();
    await expect(grant).toHaveCount(0);
  });
});

test.describe('Custom roles', () => {
  test('creates a role, edits it without losing what it cannot edit, and drops it', async ({ app, page }) => {
    await openUsers(app, page);
    await users(page).getByTestId('user-view-roles').click();
    const roles = page.getByTestId('roles-view');
    const auditor = roles.getByTestId('custom-role-auditor');
    await expect(auditor).toContainText('sales_db.orders: find');
    await expect(auditor).toContainText('{"anyResource":true}: anyAction');
    await expect(auditor).toContainText('read@sales_db');

    // Create: a collection privilege, a cluster privilege, an inherited role.
    await roles.getByTestId('create-role-btn').click();
    const editor = page.getByTestId('role-editor-modal');
    await editor.getByTestId('role-name-input').fill('orderWriter');
    await editor.getByTestId('add-privilege-btn').click();
    await editor.getByTestId('privilege-db-0').fill('sales_db');
    await editor.getByTestId('privilege-collection-0').fill('orders');
    await editor.getByTestId('privilege-actions-0').fill('find, insert');
    await editor.getByTestId('add-privilege-btn').click();
    await choose(page, editor.getByTestId('privilege-kind-1'), 'Cluster');
    await editor.getByTestId('privilege-actions-1').fill('serverStatus');
    await editor.getByTestId('add-inherited-role-btn').click();
    await choose(page, editor.getByTestId('inherited-role-select-0'), 'auditor');
    await choose(page, editor.getByTestId('inherited-role-db-0'), 'sales_db');
    const created = await callFrom(app, 'create_role', () => editor.getByTestId('save-role-btn').click());
    expect(created).toMatchObject({
      database: 'sales_db',
      role: 'orderWriter',
      privileges: [
        { resource: { db: 'sales_db', collection: 'orders' }, actions: ['find', 'insert'] },
        { resource: { cluster: true }, actions: ['serverStatus'] },
      ],
      roles: [{ role: 'auditor', db: 'sales_db' }],
    });
    await expect(editor).toHaveCount(0);
    await expect(roles.getByTestId('custom-role-orderWriter')).toContainText('cluster: serverStatus');

    // Edit: the anyResource privilege goes back as it came.
    await roles.getByTestId('edit-role-auditor').click();
    await expect(editor.getByTestId('role-name-input')).toBeDisabled();
    await editor.getByTestId('privilege-actions-0').fill('find, listIndexes');
    await editor.getByTestId('remove-inherited-role-0').click();
    await app.failNext('update_role', 'not authorized on sales_db to execute command { updateRole: "auditor" }');
    await editor.getByTestId('save-role-btn').click();
    await expect(editor.getByTestId('role-editor-error')).toContainText('not authorized on sales_db');
    const updated = await callFrom(app, 'update_role', () => editor.getByTestId('save-role-btn').click());
    expect(updated).toMatchObject({
      role: 'auditor',
      privileges: [
        { resource: { db: 'sales_db', collection: 'orders' }, actions: ['find', 'listIndexes'] },
        { resource: { anyResource: true }, actions: ['anyAction'] },
      ],
      roles: [],
    });
    await expect(auditor).toContainText('sales_db.orders: find, listIndexes');
    await expect(auditor).not.toContainText('read@sales_db');

    // An edit can be closed without saving.
    await roles.getByTestId('edit-role-auditor').click();
    await editor.getByTestId('close-role-editor').click();
    await expect(editor).toHaveCount(0);

    // Drop: asks first, says when it fails.
    await roles.getByTestId('drop-role-orderWriter').click();
    await page.getByTestId('dialog-cancel').click();
    expect(await app.calls('drop_role')).toHaveLength(0);
    await roles.getByTestId('drop-role-orderWriter').click();
    await app.failNext('drop_role', 'role orderWriter is in use');
    await page.getByTestId('dialog-confirm').click();
    await expect(toast(page, 'Failed to drop role: role orderWriter is in use')).toBeVisible();
    await roles.getByTestId('drop-role-orderWriter').click();
    const dropped = await callFrom(app, 'drop_role', () => page.getByTestId('dialog-confirm').click());
    expect(dropped).toMatchObject({ database: 'sales_db', role: 'orderWriter' });
    await expect(roles.getByTestId('custom-role-orderWriter')).toHaveCount(0);
  });

  test('lists the roles of another database, and says when it cannot', async ({ app, page }) => {
    await openUsers(app, page);
    await users(page).getByTestId('user-view-roles').click();
    const roles = page.getByTestId('roles-view');
    await expect(roles.getByTestId('custom-role-auditor')).toBeVisible();

    await choose(page, roles.getByTestId('roles-db-select'), 'admin');
    await expect(roles).toContainText('No custom roles in admin.');

    await app.failNext('list_custom_roles', 'not authorized on admin to execute command { rolesInfo: 1 }');
    await roles.getByTestId('refresh-roles-btn').click();
    await expect(roles).toContainText('not authorized on admin');

    await users(page).getByTestId('user-view-users').click();
    await expect(users(page).getByTestId('user-row-sales_db.app_user')).toBeVisible();
  });
});
