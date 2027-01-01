import type { Page } from '@playwright/test';
import { test, expect, type App } from '../fixtures';
import { SAMPLE_SERVER, type Doc } from '../harness/seed';
import { connectStaging, dismissHoverCards, expandCollections, STAGING_URI, view } from '../helpers';

// Comparing two collections and syncing the differences (#212).

const LIVE = [{ _id: 1, name: 'Ada', at: 1 }, { _id: 2, name: 'Bob', at: 1 }, { _id: 3, name: 'Cy', at: 1 }];
const COPY = [{ _id: 2, name: 'Bobby', at: 2 }, { _id: 3, name: 'Cy', at: 2 }, { _id: 4, name: 'Dee', at: 2 }];
const coll = (docs: Doc[]) => ({ type: 'collection', docs, indexes: [] });

async function openCompare(app: App, page: Page, profile = {}): Promise<void> {
  const servers = { [STAGING_URI]: { ...SAMPLE_SERVER, databases: { shop: { live: coll(LIVE), copy: coll(COPY) } } } };
  await connectStaging(app, page, { servers } as never, profile);
  const sidebar = page.getByRole('complementary');
  await expandCollections(page, 'shop');
  await sidebar.getByText('live', { exact: true }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Compare With…' }).click();
  await dismissHoverCards(page);
  await view(page).getByLabel('Collection').fill('copy');
}
const compare = (page: Page) => view(page).getByRole('button', { name: 'Compare', exact: true }).click();
const copy = (page: Page) => page.evaluate((uri) => window.__MQLENS_E2E__!.state.servers[uri].databases.shop.copy.docs, STAGING_URI);

test.describe('Compare and sync', () => {
  test('lists the differences, shows one side by side, and syncs without deleting', async ({ app, page }) => {
    await openCompare(app, page);
    await view(page).getByLabel('Ignore fields').fill('at');
    await compare(page);
    const tab = (name: string) => view(page).getByRole('tab', { name });
    await expect(tab('1 changed')).toBeVisible();
    await expect(view(page).getByText('1 identical')).toBeVisible();

    await view(page).getByRole('button', { name: '2', exact: true }).click();
    await expect(page.getByRole('dialog')).toContainText('Bobby');
    await page.keyboard.press('Escape');
    await tab('1 added').click();
    await expect(view(page).getByRole('button', { name: '1', exact: true })).toBeVisible();
    await tab('1 removed').click();
    await expect(view(page).getByRole('button', { name: '4', exact: true })).toBeVisible();

    await view(page).getByRole('button', { name: 'Sync…' }).click();
    await expect(page.getByRole('dialog')).toContainText('Insert 1, update 1 and delete 0 documents in shop.copy on Staging');
    expect(await copy(page)).toHaveLength(3);
    await page.getByTestId('dialog-confirm').click();
    await expect(view(page).getByRole('status')).toContainText('Inserted 1, updated 1, deleted 0');
    expect((await copy(page)).map((doc) => doc.name)).toEqual(['Bob', 'Cy', 'Dee', 'Ada']);
  });

  test('deletes only when chosen and the collection name is typed, and leaves newer documents alone', async ({ app, page }) => {
    await openCompare(app, page);
    await compare(page);
    await view(page).getByLabel('Delete removed').check();
    await page.evaluate((uri) => {
      window.__MQLENS_E2E__!.state.servers[uri].databases.shop.copy.docs[0].name = 'Mine';
    }, STAGING_URI);
    await view(page).getByRole('button', { name: 'Sync…' }).click();
    await expect(page.getByTestId('dialog-confirm')).toBeDisabled();
    await page.getByTestId('dialog-input').fill('copy');
    await page.getByTestId('dialog-confirm').click();
    await expect(view(page).getByRole('status')).toContainText('Inserted 1, updated 1, deleted 1, skipped 1');
    expect((await copy(page)).map((doc) => doc.name)).toEqual(['Mine', 'Cy', 'Ada']);
  });

  test('says why a comparison or a sync was refused', async ({ app, page }) => {
    await openCompare(app, page, { connection_mode: 'read_only' });
    await view(page).getByLabel('Filter').fill('{ name: ');
    await compare(page);
    await expect(view(page).getByRole('alert')).toBeVisible();
    expect(await app.calls('start_compare')).toHaveLength(0);

    await view(page).getByLabel('Filter').fill('{ name: "Bob" }');
    await view(page).getByLabel('Collection').fill('live');
    await compare(page);
    await expect(view(page).getByRole('alert')).toContainText('Source and target are the same collection');

    await view(page).getByLabel('Collection').fill('copy');
    await compare(page);
    await expect(view(page).getByText('0 identical')).toBeVisible();
    await view(page).getByRole('button', { name: 'Sync…' }).click();
    await page.getByTestId('dialog-confirm').click();
    await expect(view(page).getByRole('alert')).toContainText('read-only');
    expect(await copy(page)).toHaveLength(3);
  });
});
