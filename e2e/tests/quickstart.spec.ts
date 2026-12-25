import { test, expect } from '../fixtures';
import { SAMPLE_SERVER, SAMPLE_URI } from '../harness/seed';

test.describe('Quick Start', () => {
  test('Load sample data connects to the sample server and lists its databases', async ({ app, page }) => {
    await app.open();

    await page.getByTestId('qs-load-sample').click();

    await expect(page.getByRole('button', { name: 'Connection Sample (mqlens_demo)' })).toBeVisible();
    for (const db of ['admin', 'config', 'local', 'sales_db', 'user_analytics']) {
      await expect(page.getByRole('button', { name: `Database ${db}`, exact: true })).toBeVisible();
    }

    const connects = await app.calls('connect_db');
    expect(connects).toHaveLength(1);
    expect(connects[0].args).toMatchObject({ uri: SAMPLE_URI });
  });

  test('the list view shows the manager’s folders and order, connects on click, and survives a reload', async ({ app, page }) => {
    await page.addInitScript(() => {
      if (localStorage.getItem('mqlens_folders')) return;
      localStorage.setItem('mqlens_folders', JSON.stringify([{ id: 'f-ops', name: 'Ops', parentId: null }]));
      localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-b': 'f-ops' }));
      localStorage.setItem('mqlens_connection_order', JSON.stringify(['p-c', 'p-b', 'p-a']));
    });
    await app.open({
      profiles: [
        { id: 'p-a', name: 'Alpha', uri: SAMPLE_URI },
        { id: 'p-b', name: 'Bravo', uri: 'mongodb://bravo.example:27017' },
        { id: 'p-c', name: 'Charlie', uri: 'mongodb://charlie.example:27017' },
      ],
      servers: { [SAMPLE_URI]: SAMPLE_SERVER },
    });

    // Tiles by default, in the same sequence: the folder's first, then the root.
    const cards = page.locator('[data-testid^="conn-card-"]');
    await expect(cards).toHaveCount(3);
    expect(await cards.evaluateAll((els) => els.map((el) => el.getAttribute('data-testid')))).toEqual([
      'conn-card-p-b', 'conn-card-p-c', 'conn-card-p-a',
    ]);

    await page.getByTestId('qs-view-list').click();
    const list = page.getByTestId('qs-connection-list');
    await expect(list.getByTestId('qs-folder-row-f-ops')).toContainText('Ops');
    const rows = list.locator('[data-testid^="qs-conn-row-"]');
    expect(await rows.evaluateAll((els) => els.map((el) => el.getAttribute('data-testid')))).toEqual([
      'qs-conn-row-p-b', 'qs-conn-row-p-c', 'qs-conn-row-p-a',
    ]);
    await expect(list.locator('[draggable="true"]')).toHaveCount(0);

    await page.reload({ waitUntil: 'domcontentloaded' });
    await expect(page.getByTestId('qs-connection-list')).toBeVisible();

    await page.getByTestId('qs-conn-row-p-a').click();
    await expect(page.getByRole('button', { name: 'Connection Alpha' })).toBeVisible();
    const connects = await app.calls('connect_db');
    expect(connects[0].args).toMatchObject({ uri: SAMPLE_URI });
  });

  test('the list view collapses a folder and connects from the keyboard', async ({ app, page }) => {
    await page.addInitScript(() => {
      if (localStorage.getItem('mqlens_folders')) return;
      localStorage.setItem('mqlens_folders', JSON.stringify([{ id: 'f-ops', name: 'Ops', parentId: null }]));
      localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-b': 'f-ops' }));
      localStorage.setItem('mqlens_quickstart_view', 'list');
    });
    await app.open({
      profiles: [
        { id: 'p-a', name: 'Alpha', uri: SAMPLE_URI },
        { id: 'p-b', name: 'Bravo', uri: 'mongodb://bravo.example:27017' },
      ],
      servers: { [SAMPLE_URI]: SAMPLE_SERVER },
    });
    const list = page.getByTestId('qs-connection-list');
    const folder = list.getByTestId('qs-folder-btn-f-ops');
    await expect(folder).toHaveAttribute('aria-expanded', 'true');
    await expect(list.getByTestId('qs-conn-row-p-b')).toBeVisible();

    await folder.focus();
    await page.keyboard.press('Enter');
    await expect(folder).toHaveAttribute('aria-expanded', 'false');
    await expect(list.getByTestId('qs-conn-row-p-b')).toHaveCount(0);
    await list.getByTestId('qs-folder-row-f-ops').click();
    await expect(list.getByTestId('qs-conn-row-p-b')).toBeVisible();

    // A reorder made in another window shows up through the storage event.
    await page.evaluate(() => {
      localStorage.setItem('mqlens_connection_order', JSON.stringify(['p-a', 'p-b']));
      localStorage.setItem('mqlens_profile_folders', JSON.stringify({}));
      window.dispatchEvent(new StorageEvent('storage', { key: 'mqlens_connection_order' }));
    });
    await expect(list.getByTestId('qs-folder-row-f-ops')).toHaveCount(0);
    expect(await list.locator('[data-testid^="qs-conn-row-"]').evaluateAll((els) => els.map((el) => el.getAttribute('data-testid')))).toEqual([
      'qs-conn-row-p-a', 'qs-conn-row-p-b',
    ]);

    await list.getByTestId('qs-conn-btn-p-a').focus();
    await page.keyboard.press('Enter');
    await expect(page.getByRole('button', { name: 'Connection Alpha' })).toBeVisible();
    const connects = await app.calls('connect_db');
    expect(connects).toHaveLength(1);
    expect(connects[0].args).toMatchObject({ uri: SAMPLE_URI });
  });
});
