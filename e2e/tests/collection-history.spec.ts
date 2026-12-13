import type { Page } from '@playwright/test';
import { test, expect, type App } from '../fixtures';
import { callFrom, connectStaging, loadSample, openCollection, setEditorText, STAGING_URI, view } from '../helpers';

// A collection's History: every document write MQLens makes keeps the whole
// document as it was just before, and Restore puts an earlier version back,
// guarded as the toast's Undo is.

const sidebar = (page: Page) => page.getByRole('complementary');
const toast = (page: Page, text: string | RegExp) => page.getByTestId('dialog-toast').filter({ hasText: text });
const editor = (page: Page) => view(page).getByTestId('cell-editor');
const history = (page: Page) => page.getByTestId('collection-history');
const entries = (page: Page) => history(page).getByTestId('history-entry');

async function openCustomers(app: App, page: Page): Promise<void> {
  await connectStaging(app, page);
  await openCollection(page, 'sales_db', 'customers');
  await expect(view(page).getByText('Alice Smith').first()).toBeVisible();
}

async function openHistory(page: Page): Promise<void> {
  await sidebar(page).getByText('customers', { exact: true }).first().click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'History' }).click();
  await expect(history(page)).toBeVisible();
}

/** Changes a stored document behind the app's back, as another client would. */
async function changeBehind(page: Page, id: string, field: string, value: unknown): Promise<void> {
  await page.evaluate(
    ([uri, oid, name, next]) => {
      const docs = window.__MQLENS_E2E__!.state.servers[uri as string].databases.sales_db.customers.docs as Array<Record<string, any>>;
      docs.find((d) => d._id.$oid === oid)![name as string] = next;
    },
    [STAGING_URI, id, field, value] as const
  );
}

/** A stored document as `read_document` returns it. */
async function storedJson(page: Page, id: string): Promise<string> {
  return page.evaluate(
    ([uri, oid]) =>
      JSON.stringify(
        (window.__MQLENS_E2E__!.state.servers[uri as string].databases.sales_db.customers.docs as Array<Record<string, any>>).find(
          (d) => d._id.$oid === oid
        )
      ),
    [STAGING_URI, id] as const
  );
}

test.describe('Collection History', () => {
  test('lists edits, undos and deletes, and restores an edited version and a deleted document', async ({ app, page }) => {
    await openCustomers(app, page);
    await view(page).getByRole('button', { name: 'Table', exact: true }).click();

    // An edit in place, its Undo, and a delete.
    await view(page).getByText('bob@example.com', { exact: true }).dblclick();
    await editor(page).fill('"robert@example.com"');
    await editor(page).press('Enter');
    await expect(view(page).getByText('robert@example.com', { exact: true })).toBeVisible();
    await toast(page, 'Saved').getByRole('button', { name: 'Undo' }).click();
    await expect(view(page).getByText('bob@example.com', { exact: true })).toBeVisible();
    await view(page).getByTestId('delete-doc-btn').first().click();
    await page.getByTestId('dialog-confirm').click();
    await expect(view(page).getByText('Alice Smith')).toHaveCount(0);

    await openHistory(page);
    await expect(entries(page)).toHaveCount(3);
    await expect(entries(page).nth(0)).toContainText('Delete');
    await expect(entries(page).nth(0)).toContainText('603d779f4f102e3a105c3120');
    await expect(entries(page).nth(1)).toContainText('Undo');
    await expect(entries(page).nth(2)).toContainText('Edit');
    await expect(entries(page).nth(2)).toContainText('603d779f4f102e3a105c3121');

    // The edit kept Bob as he was, which is how he is again: nothing to restore.
    await entries(page).nth(2).click();
    await expect(history(page).getByTestId('history-restore-note')).toContainText('matches the current document');
    await expect(history(page).getByTestId('history-restore')).toBeDisabled();

    // The undo kept robert@: the diff shows it against the current bob@.
    await entries(page).nth(1).click();
    await expect(history(page).getByTestId('diff-left')).toContainText('bob@example.com');
    await expect(history(page).getByTestId('diff-right')).toContainText('robert@example.com');
    await history(page).getByTestId('history-restore').click();
    await expect(page.getByTestId('dialog-title')).toHaveText('Restore document');
    const current = await storedJson(page, '603d779f4f102e3a105c3121');
    const restored = await callFrom(app, 'update_document', () => page.getByTestId('dialog-confirm').click());
    // Both versions go as read. Converted, an unchanged 2.0 would reach the
    // backend as 2 on one side only and be written without a guard (#618 review).
    expect(restored.original).toBe(current);
    expect(JSON.parse(String(restored.edited)).email).toBe('robert@example.com');
    // Only while the document still holds what the diff showed.
    expect(JSON.parse(String(restored.filter)).email).toEqual({ $eq: 'bob@example.com', $not: { $type: 'array' } });
    await expect(toast(page, 'Restored a document in customers')).toBeVisible();
    // The restore is a write too, and is listed first.
    await expect(entries(page)).toHaveCount(4);
    await expect(entries(page).nth(0)).toContainText('Restore');

    // The deleted document is inserted again, whole.
    await entries(page).nth(1).click();
    await expect(history(page).getByTestId('diff-right')).toContainText('Alice Smith');
    await history(page).getByTestId('history-restore').click();
    const inserted = await callFrom(app, 'insert_document', () => page.getByTestId('dialog-confirm').click());
    expect(JSON.parse(String(inserted.document))).toMatchObject({ name: 'Alice Smith', address: { city: 'New York' } });
    await expect(toast(page, 'Restored a document in customers').last()).toBeVisible();
    await expect(entries(page)).toHaveCount(5);
    // A re-insert had nothing before it to put back.
    await entries(page).nth(0).click();
    await expect(history(page).getByTestId('history-restore-note')).toContainText('did not exist before this write');
    await expect(history(page).getByTestId('history-restore')).toHaveCount(0);

    await page.keyboard.press('Escape');
    await expect(history(page)).toHaveCount(0);
    await expect(view(page).getByText('Alice Smith').first()).toBeVisible();
    await expect(view(page).getByText('robert@example.com', { exact: true })).toBeVisible();
  });

  test('keeps the whole document even when the tab shows only part of it', async ({ app, page }) => {
    await openCustomers(app, page);
    await view(page).getByTestId('query-options-toggle').click();
    await setEditorText(page, view(page).getByTestId('projection-query-input'), '{ email: 1 }');
    await view(page).getByRole('button', { name: 'Run', exact: true }).click();
    await expect(view(page).getByText('Alice Smith')).toHaveCount(0);
    await view(page).getByRole('button', { name: 'Table', exact: true }).click();
    await view(page).getByText('alice@example.com', { exact: true }).dblclick();
    await editor(page).fill('"ada@example.com"');
    await editor(page).press('Enter');
    await expect(toast(page, 'Saved')).toBeVisible();

    const recorded = (await app.calls('record_write_history')).map((c) => c.args as { entry: { op: string; doc: string } });
    expect(recorded).toHaveLength(1);
    expect(JSON.parse(recorded[0].entry.doc)).toMatchObject({ name: 'Alice Smith', email: 'alice@example.com', tier: 'Premium' });
  });

  test('will not restore over a document changed since its diff was shown', async ({ app, page }) => {
    await openCustomers(app, page);
    await view(page).getByRole('button', { name: 'Table', exact: true }).click();
    await view(page).getByText('alice@example.com', { exact: true }).dblclick();
    await editor(page).fill('"ada@example.com"');
    await editor(page).press('Enter');
    await expect(view(page).getByText('ada@example.com', { exact: true })).toBeVisible();

    await openHistory(page);
    await entries(page).first().click();
    await expect(history(page).getByTestId('diff-left')).toContainText('ada@example.com');
    await changeBehind(page, '603d779f4f102e3a105c3120', 'email', 'eve@example.com');

    await history(page).getByTestId('history-restore').click();
    await callFrom(app, 'update_document', () => page.getByTestId('dialog-confirm').click());
    await expect(toast(page, 'changed since')).toBeVisible();
    // Shown as it is now, so the next Restore is made from what is there.
    await expect(history(page).getByTestId('diff-left')).toContainText('eve@example.com');

    // Cancelling the confirmation writes nothing.
    const writes = (await app.calls('update_document')).length;
    await history(page).getByTestId('history-restore').click();
    await page.getByTestId('dialog-cancel').click();
    expect(await app.calls('update_document')).toHaveLength(writes);
  });

  test('says why a deleted document could not be inserted again', async ({ app, page }) => {
    await openCustomers(app, page);
    await view(page).getByTestId('delete-doc-btn').first().click();
    await page.getByTestId('dialog-confirm').click();
    await expect(view(page).getByText('Alice Smith')).toHaveCount(0);

    await openHistory(page);
    await entries(page).first().click();
    await history(page).getByTestId('history-restore').click();
    await app.failNext('insert_document', 'E11000 duplicate key error');
    await page.getByTestId('dialog-confirm').click();
    await expect(toast(page, /Could not restore the document: .*E11000/)).toBeVisible();
    await expect(entries(page)).toHaveCount(1);
  });

  test('lists Update Many and Delete Many without their documents', async ({ app, page }) => {
    await openCustomers(app, page);
    await setEditorText(page, view(page).getByTestId('query-filter-input'), '{ tier: "Standard" }');
    await view(page).getByRole('button', { name: 'Run', exact: true }).click();
    await expect(view(page).getByText('Alice Smith')).toHaveCount(0);

    await view(page).getByTestId('bulk-write-menu-btn').click();
    await page.getByTestId('update-many-btn').click();
    await setEditorText(page, page.getByTestId('update-many-editor'), '{ $set: { tier: "Gold" } }');
    await page.getByTestId('update-many-submit').click();
    await expect(toast(page, 'Modified')).toBeVisible();
    await view(page).getByTestId('bulk-write-menu-btn').click();
    await page.getByTestId('delete-many-btn').click();
    await page.getByTestId('dialog-confirm').click();
    await expect(toast(page, 'Deleted')).toBeVisible();

    await openHistory(page);
    await expect(history(page)).toContainText('Update Many and Delete Many are listed, but their documents are not recorded');
    await expect(entries(page)).toHaveCount(2);
    await expect(entries(page).nth(0)).toContainText('Delete Many');
    await expect(entries(page).nth(1)).toContainText('Update Many');
    await expect(entries(page).nth(1)).toContainText('Standard');
    await entries(page).nth(1).click();
    await expect(history(page).getByTestId('history-restore-note')).toContainText('not recorded');
    await expect(history(page).getByTestId('history-restore')).toHaveCount(0);
  });

  test('will not restore a version a filter cannot guard, as Undo will not', async ({ app, page }) => {
    await openCustomers(app, page);
    await view(page).getByRole('button', { name: 'Table', exact: true }).click();
    await view(page).getByText('alice@example.com', { exact: true }).dblclick();
    await editor(page).fill('"ada@example.com"');
    await editor(page).press('Enter');
    await expect(toast(page, 'Saved')).toBeVisible();
    // Another client adds a field whose name a filter would read as a path.
    await changeBehind(page, '603d779f4f102e3a105c3120', 'a.b', 1);

    await openHistory(page);
    await entries(page).first().click();
    await expect(history(page).getByTestId('history-restore-note')).toContainText('cannot be restored safely');
    await expect(history(page).getByTestId('history-restore')).toBeDisabled();
  });

  test('says why the history or the current document could not be read', async ({ app, page }) => {
    await openCustomers(app, page);
    await view(page).getByTestId('delete-doc-btn').first().click();
    await page.getByTestId('dialog-confirm').click();
    await expect(view(page).getByText('Alice Smith')).toHaveCount(0);

    await app.failNext('load_write_history', 'history file is locked');
    await openHistory(page);
    await expect(history(page)).toContainText('Could not load the history: history file is locked');
    await page.keyboard.press('Escape');

    await openHistory(page);
    // Not read is not missing: no Restore that would insert it again.
    await app.failNext('read_document', 'connection reset');
    await entries(page).first().click();
    await expect(history(page).getByTestId('history-restore-note')).toContainText('Could not read the current document: connection reset');
    await expect(history(page).getByTestId('history-restore')).toBeDisabled();
    await expect(history(page).getByTestId('diff-right')).toHaveCount(0);
  });

  // The sample connection drops every write, so there is nothing to list.
  test('keeps no history of writes to the sample connection', async ({ app, page }) => {
    await app.open();
    await loadSample(page);
    await openCollection(page, 'sales_db', 'customers');
    await expect(view(page).getByText('Alice Smith').first()).toBeVisible();
    await callFrom(app, 'delete_document', async () => {
      await view(page).getByTestId('delete-doc-btn').first().click();
      await page.getByTestId('dialog-confirm').click();
    });
    await expect(toast(page, 'Document deleted')).toBeVisible();
    expect(await app.calls('record_write_history')).toHaveLength(0);
  });

  // A read for an entry no longer selected must not replace the selected
  // entry's, or its diff disappears (#618 review).
  test("keeps the selected entry's diff when an earlier read lands late", async ({ app, page }) => {
    await openCustomers(app, page);
    await view(page).getByRole('button', { name: 'Table', exact: true }).click();
    for (const [from, to] of [['alice', 'ada'], ['bob', 'robert']]) {
      await view(page).getByText(`${from}@example.com`, { exact: true }).dblclick();
      await editor(page).fill(`"${to}@example.com"`);
      await editor(page).press('Enter');
      await expect(view(page).getByText(`${to}@example.com`, { exact: true })).toBeVisible();
    }

    await openHistory(page);
    await expect(entries(page)).toHaveCount(2);
    const release = await app.hold('read_document');
    await entries(page).nth(1).click();
    await entries(page).nth(0).click();
    await expect(history(page).getByTestId('diff-right')).toContainText('bob@example.com');
    await release();
    await page.evaluate(() => new Promise((r) => setTimeout(r, 100)));
    await expect(history(page).getByTestId('diff-right')).toContainText('bob@example.com');
    await expect(history(page).getByTestId('history-restore')).toBeEnabled();
  });

  // The backend reads History's documents as canonical Extended JSON, so a
  // numeric _id comes back {"$numberInt": "7"}, while the grid and the write
  // tracking name the document by its bare 7. A restore must keep the entry's
  // form, or an editor open on the document would not see the write (#618 review).
  test('records a restore under the _id the grid uses', async ({ app, page }) => {
    await openCustomers(app, page);
    await page.evaluate((uri) => {
      const e2e = window.__MQLENS_E2E__! as unknown as { handlers: Map<string, (args: Record<string, unknown>) => unknown> };
      (window.__MQLENS_E2E__!.state.servers[uri].databases.sales_db.customers.docs as Array<Record<string, unknown>>).push({
        _id: 7, name: 'Nina Seven', email: 'nina@example.com',
      });
      // The backend's canonical form, in what Restore reads and in what an
      // edit returns as the document it replaced.
      const canonical = (found: string | null) => found && found.replace(/^{"_id":7,/, '{"_id":{"$numberInt":"7"},');
      const read = e2e.handlers.get('read_document')!;
      e2e.handlers.set('read_document', (args) => canonical(read(args) as string | null));
      const update = e2e.handlers.get('update_document')!;
      e2e.handlers.set('update_document', (args) => {
        const wrote = update(args) as { count: number; before: string | null };
        return { ...wrote, before: canonical(wrote.before) };
      });
    }, STAGING_URI);
    await view(page).getByRole('button', { name: 'Run', exact: true }).click();
    await view(page).getByRole('button', { name: 'Table', exact: true }).click();
    await view(page).getByText('nina@example.com', { exact: true }).dblclick();
    await editor(page).fill('"nine@example.com"');
    await editor(page).press('Enter');
    await expect(view(page).getByText('nine@example.com', { exact: true })).toBeVisible();

    await openHistory(page);
    await entries(page).first().click();
    await history(page).getByTestId('history-restore').click();
    await page.getByTestId('dialog-confirm').click();
    await expect(toast(page, 'Restored a document in customers')).toBeVisible();
    const recorded = (await app.calls('record_write_history')).map((c) => (c.args as { entry: { op: string; id: string } }).entry);
    expect(recorded.map((e) => [e.op, e.id])).toEqual([['edit', '7'], ['restore', '7']]);
  });

  // The write matches even when another client already wrote the same value
  // (findAndModify reports a match, not a change), so it is listed.
  test('lists an edit whose value another client had already written', async ({ app, page }) => {
    await openCustomers(app, page);
    await view(page).getByRole('button', { name: 'Table', exact: true }).click();
    await changeBehind(page, '603d779f4f102e3a105c3121', 'email', 'robert@example.com');
    await view(page).getByText('bob@example.com', { exact: true }).dblclick();
    await editor(page).fill('"robert@example.com"');
    await editor(page).press('Enter');
    await expect(view(page).getByText('robert@example.com', { exact: true })).toBeVisible();

    await openHistory(page);
    await expect(entries(page)).toHaveCount(1);
    await expect(entries(page).first()).toContainText('Edit');
  });

  test('says when a collection has no history yet', async ({ app, page }) => {
    await openCustomers(app, page);
    await openHistory(page);
    await expect(history(page)).toContainText('No writes from MQLens yet');
    await history(page).getByRole('button', { name: 'Close' }).click();
    await expect(history(page)).toHaveCount(0);
  });
});
