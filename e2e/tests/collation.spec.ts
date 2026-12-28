import type { Page } from '@playwright/test';
import { test, expect, type App } from '../fixtures';
import { callFrom, connectStaging, getEditorText, openCollection, view } from '../helpers';

// A query's collation (#214): chosen once beside the query, then used by
// everything that reads or writes by that query.

const EN2 = '{"locale":"en","strength":2}';
const button = (page: Page) => view(page).getByTestId('collation-btn');
const run = (page: Page) => view(page).getByRole('button', { name: 'Run', exact: true }).click();

async function openCustomers(app: App, page: Page): Promise<void> {
  await connectStaging(app, page);
  await openCollection(page, 'sales_db', 'customers');
  await expect(view(page).getByText('Alice Smith').first()).toBeVisible();
}

async function chooseEnglishIgnoringCase(page: Page): Promise<void> {
  await button(page).click();
  // Its options mean nothing without a locale.
  await expect(page.getByTestId('collation-strength')).toBeDisabled();
  await page.getByTestId('collation-locale').click();
  await page.keyboard.type('english en');
  await page.getByRole('option', { name: 'English en', exact: true }).click();
  await page.getByTestId('collation-strength').selectOption('2');
  await page.keyboard.press('Escape');
  await expect(button(page)).toHaveText('Collation: en · 2');
}

test.describe('Collation', () => {
  test('is used by a find, its count, the generated code and a bulk delete', async ({ app, page }) => {
    await openCustomers(app, page);
    await chooseEnglishIgnoringCase(page);

    expect((await callFrom(app, 'execute_mql_query', () => run(page))).collation).toBe(EN2);
    await expect.poll(async () => (await app.calls('count_documents')).at(-1)?.args).toMatchObject({ collation: EN2 });

    await view(page).getByTestId('query-code-tab').click();
    await expect(view(page)).toContainText('.collation(');
    await view(page).getByTestId('explain-plan-tab').click();
    await expect.poll(async () => (await app.calls('explain_mql_query')).at(-1)?.args).toMatchObject({ collation: EN2 });

    await view(page).getByRole('button', { name: 'Results', exact: true }).click();
    await view(page).getByTestId('bulk-write-menu-btn').click();
    await page.getByTestId('delete-many-btn').click();
    const deleted = await callFrom(app, 'delete_many', () => page.getByTestId('dialog-confirm').click());
    expect(deleted.collation).toBe(EN2);
  });

  test('is written into the code for every language, for a find and a pipeline', async ({ app, page }) => {
    await openCustomers(app, page);
    await chooseEnglishIgnoringCase(page);
    await button(page).click();
    await page.getByTestId('collation-caseFirst').selectOption('upper');
    await page.getByTestId('collation-numericOrdering').click();
    await page.keyboard.press('Escape');
    const expectInCode = async (expected: Record<string, string>) => {
      await view(page).getByTestId('query-code-tab').click();
      for (const [language, text] of Object.entries(expected)) {
        await view(page).getByTestId('query-code-lang').selectOption(language);
        await expect.poll(() => getEditorText(page, view(page).getByTestId('query-code-content')), language).toContain(text);
      }
    };
    await run(page);
    await expectInCode({
      'Node.js': '.collation(',
      Python: '.collation(Collation(**loads(',
      Java: '.collationCaseFirst(CollationCaseFirst.UPPER).numericOrdering(true)',
      'C#': 'Collation.FromBsonDocument(',
      Go: 'SetCollation(&options.Collation{',
    });

    await view(page).getByTestId('mode-aggregate-tab').click();
    await run(page);
    await expectInCode({
      'Node.js': 'aggregate(pipeline, { collation:',
      Python: 'collation=Collation(',
      Java: 'collationStrength(CollationStrength.SECONDARY)',
      'C#': 'Collation.FromBsonDocument(',
      Go: 'options.Aggregate().SetCollation(',
    });
  });

  test('plain byte comparison takes no options', async ({ app, page }) => {
    await openCustomers(app, page);
    await chooseEnglishIgnoringCase(page);
    await button(page).click();
    await page.getByTestId('collation-locale').click();
    await page.keyboard.type('simple');
    await page.getByRole('option', { name: /simple/ }).click();
    await expect(page.getByTestId('collation-strength')).toBeDisabled();
    await page.keyboard.press('Escape');
    expect((await callFrom(app, 'execute_mql_query', () => run(page))).collation).toBe('{"locale":"simple"}');
  });

  test('is used by a pipeline and by an export of its results', async ({ app, page }) => {
    await openCustomers(app, page);
    await view(page).getByTestId('mode-aggregate-tab').click();
    await chooseEnglishIgnoringCase(page);
    expect((await callFrom(app, 'execute_aggregate', () => run(page))).collation).toBe(EN2);

    await view(page).getByTestId('export-btn').click();
    await expect(button(page)).toHaveText('Collation: en · 2');
    const preview = await callFrom(app, 'preview_export', () => view(page).getByRole('button', { name: /preview/i }).first().click());
    expect(preview.options).toMatchObject({ collation: EN2 });
  });

  test('can be cleared, and a history entry brings it back', async ({ app, page }) => {
    await openCustomers(app, page);
    await chooseEnglishIgnoringCase(page);
    await run(page);
    await button(page).click();
    await page.getByTestId('collation-clear').click();
    await page.keyboard.press('Escape');
    await expect(button(page)).toHaveText('Collation');
    expect((await callFrom(app, 'execute_mql_query', () => run(page))).collation).toBeUndefined();

    await view(page).getByTestId('history-btn').click();
    await page.getByRole('menuitem', { name: /en · 2/ }).click();
    await expect(button(page)).toHaveText('Collation: en · 2');
  });
});
