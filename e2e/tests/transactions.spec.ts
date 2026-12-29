import type { Page } from '@playwright/test';
import { test, expect, type App } from '../fixtures';
import type { Seed } from '../harness/seed';
import { callFrom, connectStaging, dismissHoverCards, expandCollections, STAGING_URI, view } from '../helpers';

// Writes queued and run as one transaction (#213).

const REPLICA_SET: Seed = { monitoring: { replSet: { isReplicaSet: true, clusterType: 'replica_set', set: 'rs0', myStateStr: 'PRIMARY', mongoVersion: '7.0.5', members: [] } } };
const op = (page: Page, n: number) => page.getByTestId(`transaction-op-${n}`);
const customers = (page: Page) =>
  page.evaluate((uri) => window.__MQLENS_E2E__!.state.servers[uri].databases.sales_db.customers.docs as Array<Record<string, unknown>>, STAGING_URI);
const names = async (page: Page) => (await customers(page)).map((doc) => doc.name);

async function openTransaction(app: App, page: Page, seed: Seed = REPLICA_SET, profile = {}, database = 'sales_db'): Promise<void> {
  await connectStaging(app, page, seed, profile);
  await page.getByRole('complementary').getByRole('button', { name: `Database ${database}` }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'New Transaction', exact: true }).click();
  await dismissHoverCards(page);
}

/** Queues an insert of Zed, then a delete of every customer matching `filter`. */
async function queue(page: Page, filter: string): Promise<void> {
  await page.getByRole('button', { name: 'Add operation' }).click();
  await op(page, 0).getByLabel('Collection').fill('customers');
  await op(page, 0).getByLabel('Document').fill('{ name: "Zed" }');
  await page.getByRole('button', { name: 'Add operation' }).click();
  await op(page, 1).getByLabel('Operation', { exact: true }).selectOption('delete');
  await op(page, 1).getByLabel('Filter').fill(filter);
}

test.describe('Transactions', () => {
  test('a test shows what would happen and changes nothing, and a commit keeps it all', async ({ app, page }) => {
    await openTransaction(app, page);
    const before = await names(page);
    await queue(page, '{ name: "Zed" }');

    await page.getByRole('button', { name: 'Test', exact: true }).click();
    await expect(page.getByRole('status')).toContainText('Nothing was changed');
    await expect(op(page, 1)).toContainText('1 matched, 1 changed');
    expect(await names(page)).toEqual(before);

    await op(page, 1).getByRole('button', { name: 'Remove operation' }).click();
    await page.getByRole('button', { name: 'Commit', exact: true }).click();
    await expect(page.getByRole('status')).toContainText('Committed 1 operation.');
    expect(await names(page)).toEqual([...before, 'Zed']);
    await expect(op(page, 0)).toHaveCount(0);
  });

  test('one failing operation takes back the ones before it', async ({ app, page }) => {
    await openTransaction(app, page);
    const before = await names(page);
    await queue(page, '{}');
    const [first] = await customers(page);
    await op(page, 1).getByLabel('Operation', { exact: true }).selectOption('insert');
    await op(page, 1).getByLabel('Document').fill(JSON.stringify({ _id: first._id }));
    await page.getByRole('button', { name: 'Commit', exact: true }).click();

    await expect(page.getByRole('alert')).toContainText('Operation 2 failed, so everything was rolled back');
    await expect(op(page, 1)).toContainText('duplicate key');
    expect(await names(page)).toEqual(before);
  });

  test('a commit that deletes many asks for the database name on a safeguarded connection', async ({ app, page }) => {
    await openTransaction(app, page, REPLICA_SET, { connection_mode: 'confirm_destructive' });
    await queue(page, '{}');
    await op(page, 1).getByLabel('All matching documents').check();
    await page.getByRole('button', { name: 'Commit', exact: true }).click();
    await expect(page.getByTestId('dialog-confirm')).toBeDisabled();
    expect(await app.calls('run_transaction')).toHaveLength(0);
    await page.getByTestId('dialog-input').fill('sales_db');
    await page.getByTestId('dialog-confirm').click();
    await expect(page.getByRole('status')).toContainText('Committed 2 operations.');
    expect(await names(page)).toEqual([]);
  });

  test('an update of many asks first, and leaves the data alone when it is refused or cannot be read', async ({ app, page }) => {
    await openTransaction(app, page);
    await queue(page, '{}');
    await op(page, 1).getByLabel('Operation', { exact: true }).selectOption('update');
    await op(page, 1).getByLabel('Update', { exact: true }).fill('{ $set: { name: ');
    await page.getByRole('button', { name: 'Test', exact: true }).click();
    await expect(page.getByRole('alert')).toContainText('Operation 2');
    expect(await app.calls('run_transaction')).toHaveLength(0);

    await op(page, 1).getByLabel('Update', { exact: true }).fill('{ $set: { name: "Same" } }');
    await op(page, 1).getByLabel('All matching documents').check();
    await page.getByRole('button', { name: 'Commit', exact: true }).click();
    await expect(page.getByRole('dialog')).toContainText('sales_db.customers');
    await page.getByTestId('dialog-cancel').click();
    expect(await app.calls('run_transaction')).toHaveLength(0);

    await page.getByRole('button', { name: 'Commit', exact: true }).click();
    await page.getByTestId('dialog-confirm').click();
    await expect(page.getByRole('status')).toContainText('Committed 2 operations.');
    expect(new Set(await names(page))).toEqual(new Set(['Same']));
  });

  test('a standalone server says it has no transactions, and the tab comes back once', async ({ app, page }) => {
    await openTransaction(app, page, {});
    await queue(page, '{}');
    await page.getByRole('button', { name: 'Commit', exact: true }).click();
    await expect(page.getByRole('alert')).toContainText('Transactions need a replica set');
    await page.getByRole('complementary').getByRole('button', { name: 'Database sales_db' }).click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'New Transaction', exact: true }).click();
    await expect(view(page).getByTestId('transaction-view')).toHaveCount(1);
    // The queue is still there.
    await expect(op(page, 1)).toBeVisible();
  });

  test('a queue follows its database to a new name', async ({ app, page }) => {
    await openTransaction(app, page, REPLICA_SET, {}, 'user_analytics');
    await queue(page, '{ name: "Zed" }');
    await page.getByRole('complementary').getByRole('button', { name: 'Database user_analytics' }).click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Rename Database', exact: true }).click();
    await page.getByTestId('dialog-input').fill('analytics');
    await page.getByTestId('dialog-confirm').click();
    await callFrom(app, 'rename_database', () => page.getByTestId('dialog-confirm').click());
    await expect(op(page, 0).getByLabel('Database')).toHaveValue('analytics');
    await expect(op(page, 1).getByLabel('Filter')).toHaveValue('{ name: "Zed" }');
  });

  test('a queue follows renames in databases other than its own', async ({ app, page }) => {
    await openTransaction(app, page);
    await queue(page, '{ name: "Zed" }');
    await op(page, 0).getByLabel('Database').fill('user_analytics');
    await op(page, 0).getByLabel('Collection').fill('events');
    const sidebar = page.getByRole('complementary');
    await sidebar.getByRole('button', { name: 'Database user_analytics' }).click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Rename Database', exact: true }).click();
    await page.getByTestId('dialog-input').fill('analytics');
    await page.getByTestId('dialog-confirm').click();
    await callFrom(app, 'rename_database', () => page.getByTestId('dialog-confirm').click());
    await expect(op(page, 0).getByLabel('Database')).toHaveValue('analytics');
    await expect(op(page, 1).getByLabel('Database')).toHaveValue('sales_db');

    await expandCollections(page, 'sales_db');
    await sidebar.getByText('customers', { exact: true }).first().click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Rename Collection', exact: true }).click();
    await page.getByTestId('dialog-input').fill('clients');
    await callFrom(app, 'rename_collection', () => page.getByTestId('dialog-confirm').click());
    await expect(op(page, 1).getByLabel('Collection')).toHaveValue('clients');
    await expect(op(page, 0).getByLabel('Collection')).toHaveValue('events');
  });

  test('a tab with queued writes stays in its window', async ({ app, page }) => {
    await openTransaction(app, page);
    await queue(page, '{ name: "Zed" }');
    const detach = async () => {
      await page.getByTestId('workspace-tab-strip').getByText(/Transaction/).click({ button: 'right' });
      await page.getByTestId('context-menu').getByRole('menuitem', { name: 'Detach to New Window' }).click();
    };
    await detach();
    await expect(page.getByTestId('dialog-toast')).toContainText('Commit or remove the queued operations before moving this tab.');
    expect(await app.calls('workspace_detach_tab')).toHaveLength(0);

    await op(page, 1).getByRole('button', { name: 'Remove operation' }).click();
    await op(page, 0).getByRole('button', { name: 'Remove operation' }).click();
    await callFrom(app, 'workspace_detach_tab', detach);
  });

  test('only a document is sent, and an empty ObjectId() or Date() makes a new value', async ({ app, page }) => {
    await openTransaction(app, page);
    await queue(page, '{ name: "Zed" }');
    await op(page, 0).getByLabel('Document').fill('["Zed"]');
    await page.getByRole('button', { name: 'Commit', exact: true }).click();
    await expect(page.getByRole('alert')).toContainText('Operation 1');
    expect(await app.calls('run_transaction')).toHaveLength(0);

    await op(page, 0).getByLabel('Document').fill('{ name: "Amy", ref: ObjectId(), at: ISODate() }');
    await page.getByRole('button', { name: 'Commit', exact: true }).click();
    await expect(page.getByRole('status')).toContainText('Committed 2 operations.');
    const amy = (await customers(page)).find((doc) => doc.name === 'Amy');
    expect(amy).toMatchObject({ ref: { $oid: expect.stringMatching(/^[0-9a-f]{24}$/) }, at: { $date: expect.anything() } });
  });
});
