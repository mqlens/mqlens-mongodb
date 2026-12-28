import type { Page } from '@playwright/test';
import { test, expect, type App } from '../fixtures';
import { callFrom, connectStaging, getEditorText, openCollection, pickStageOperator, setEditorText, view } from '../helpers';

// Each aggregation stage can show its first 20 input and output documents side
// by side, run apart from the results grid, and links to its operator's docs.

const stage = (page: Page, index: number) => view(page).getByTestId(`pipeline-stage-${index}`);
const pipelines = async (app: App) =>
  (await app.calls('execute_aggregate')).map((call) => JSON.parse((call.args as { pipeline: string }).pipeline));

async function openPipeline(app: App, page: Page): Promise<void> {
  await connectStaging(app, page);
  await openCollection(page, 'sales_db', 'customers');
  await expect(view(page).getByText('Alice Smith').first()).toBeVisible();
  await view(page).getByTestId('mode-aggregate-tab').click();
  await setEditorText(page, stage(page, 0), '{ tier: "Premium" }');
  await view(page).getByRole('button', { name: /add stage/i }).click();
  await pickStageOperator(page, stage(page, 1), '$group');
  await setEditorText(page, stage(page, 1), '{ _id: "$tier", n: { $sum: 1 } }');
}

test.describe('Aggregation stage operator picker', () => {
  test('is searched and picked from the keyboard alone, then hands focus to the stage editor', async ({ app, page }) => {
    await connectStaging(app, page);
    await openCollection(page, 'sales_db', 'customers');
    await expect(view(page).getByText('Alice Smith').first()).toBeVisible();
    await view(page).getByTestId('mode-aggregate-tab').click();
    const picker = stage(page, 0).getByRole('combobox', { name: 'Stage 1 operator' });
    await expect(picker).toHaveText('$match');

    // Typing filters the list; each stage carries a one-line description.
    await picker.focus();
    await page.keyboard.press('Enter');
    await page.keyboard.type('lookup');
    await expect(page.getByRole('option', { name: /^\$lookup\s/ })).toContainText('Joins documents from another collection');
    await expect(page.getByRole('option', { name: /^\$match\s/ })).toHaveCount(0);
    // Escape closes it without a choice, and focus goes back to the picker.
    await page.keyboard.press('Escape');
    await expect(picker).toBeFocused();
    await expect(picker).toHaveText('$match');

    // The best match is on top, highlighted and scrolled into view.
    await page.keyboard.press('Enter');
    await page.keyboard.type('$sort');
    const best = page.getByRole('option', { name: /^\$sort\s/ });
    await expect(best).toHaveAttribute('aria-selected', 'true');
    await expect(best).toBeInViewport({ ratio: 1 });
    await page.keyboard.press('Escape');
    await expect(picker).toBeFocused();

    // Arrow keys and Enter pick; the operator's template goes into the stage.
    await page.keyboard.press('Enter');
    await page.keyboard.type('$bucket');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    await expect(picker).toHaveText('$bucketAuto');
    expect(await getEditorText(page, stage(page, 0))).toContain('"buckets": 5');

    // Focus is in the stage editor now, so typing lands in its body.
    await expect(stage(page, 0).locator('.monaco-editor.focused')).toBeVisible();
    await page.keyboard.type('42');
    await expect.poll(() => getEditorText(page, stage(page, 0))).toContain('42');

    // The docs link follows the picked operator.
    await view(page).getByRole('button', { name: '$bucketAuto documentation' }).click();
    await expect
      .poll(async () => (await app.calls('plugin:opener|open_url')).map((call) => (call.args as { url: string }).url))
      .toContain('https://www.mongodb.com/docs/manual/reference/operator/aggregation/bucketAuto/');
  });

  test('a stage that moves after a pick does not take focus again', async ({ app, page }) => {
    await openPipeline(app, page);
    const first = await getEditorText(page, stage(page, 0));
    // Pick on stage 2; its editor takes focus.
    await stage(page, 1).getByRole('combobox', { name: 'Stage 2 operator' }).click();
    await page.keyboard.type('$sort');
    await page.keyboard.press('Enter');
    await expect(stage(page, 1).getByRole('combobox', { name: 'Stage 2 operator' })).toHaveText('$sort');
    await expect(stage(page, 1).locator('.monaco-editor.focused')).toBeVisible();
    // Stage 1's body is mongosh syntax and Run accepts it: no invalid outline
    // now that focus is elsewhere.
    await expect(stage(page, 0)).not.toHaveClass(/border-destructive/);

    // Move it up from the keyboard: focus stays on the button, so typing
    // reaches neither stage's body.
    const moveUp = view(page).getByRole('button', { name: 'Move stage 2 up' });
    await moveUp.focus();
    await page.keyboard.press('Enter');
    await expect(stage(page, 0).getByRole('combobox', { name: 'Stage 1 operator' })).toHaveText('$sort');
    await page.keyboard.type('x');
    expect(await getEditorText(page, stage(page, 0))).not.toContain('x');
    expect(await getEditorText(page, stage(page, 1))).toBe(first);
  });
});

test.describe('Aggregation stage preview', () => {
  test("shows a stage's input beside its output without running the pipeline into the results", async ({ app, page }) => {
    await openPipeline(app, page);

    await view(page).getByRole('button', { name: 'Preview stage 2' }).click();

    await expect(view(page).getByTestId('stage-preview-input-1')).toContainText('"name" : "Alice Smith"');
    await expect(view(page).getByTestId('stage-preview-output-1')).toContainText('"_id" : "Premium"');
    const runs = await pipelines(app);
    expect(runs).toHaveLength(2);
    expect(runs.every((p) => JSON.stringify(p.at(-1)) === '{"$limit":20}')).toBe(true);

    // Refresh re-runs it; a second click on the toggle closes it.
    await view(page).getByRole('button', { name: 'Refresh preview' }).click();
    await expect.poll(async () => (await pipelines(app)).length).toBe(4);
    await view(page).getByRole('button', { name: 'Preview stage 2' }).click();
    await expect(view(page).getByTestId('stage-preview-1')).toHaveCount(0);
  });

  test('says why a preview failed, and links the operator docs', async ({ app, page }) => {
    await openPipeline(app, page);

    await app.failNext('execute_aggregate', 'unknown group operator');
    await view(page).getByRole('button', { name: 'Preview stage 2' }).click();
    await expect(view(page).getByTestId('stage-preview-1')).toContainText('unknown group operator');

    await view(page).getByRole('button', { name: '$group documentation' }).click();
    await expect
      .poll(async () => (await app.calls('plugin:opener|open_url')).map((call) => (call.args as { url: string }).url))
      .toContain('https://www.mongodb.com/docs/manual/reference/operator/aggregation/group/');
  });

  test('says when a side has no documents, and when a stage body does not parse', async ({ app, page }) => {
    await connectStaging(app, page);
    await openCollection(page, 'sales_db', 'customers');
    await expect(view(page).getByText('Alice Smith').first()).toBeVisible();
    await view(page).getByTestId('mode-aggregate-tab').click();
    await setEditorText(page, stage(page, 0), '{ tier: "Nobody" }');

    await view(page).getByRole('button', { name: 'Preview stage 1' }).click();
    await expect(view(page).getByTestId('stage-preview-output-0')).toContainText('No documents');

    await setEditorText(page, stage(page, 0), '{ tier }');
    await view(page).getByRole('button', { name: 'Refresh preview' }).click();
    await expect(view(page).getByTestId('stage-preview-0').getByRole('alert')).toHaveText('Invalid query');
  });

  test("closes the old pipeline's previews when a saved pipeline replaces it (#555 review)", async ({ app, page }) => {
    await openPipeline(app, page);
    await view(page).getByRole('button', { name: 'Save query', exact: true }).click();
    await page.getByTestId('save-query-item').click();
    await page.getByTestId('dialog-input').fill('Premium by tier');
    const saved = await callFrom(app, 'save_query', () => page.getByTestId('dialog-confirm').click());
    const id = (saved.saved as { id: string }).id;

    await view(page).getByRole('button', { name: 'Preview stage 1' }).click();
    await expect(view(page).getByTestId('stage-preview-output-0')).toContainText('"tier" : "Premium"');

    // The saved pipeline's first stage takes the same id as the one previewed.
    await view(page).getByRole('button', { name: 'Load query', exact: true }).click();
    await page.getByTestId(`saved-query-${id}`).click();
    await page.keyboard.press('Escape');
    await expect(view(page).getByTestId('stage-preview-0')).toHaveCount(0);
    await expect(view(page).getByRole('button', { name: 'Preview stage 1' })).toHaveAttribute('aria-pressed', 'false');
  });
});
