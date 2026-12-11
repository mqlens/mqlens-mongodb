import type { Page } from '@playwright/test';
import { test, expect } from '../fixtures';
import { connectStaging, dismissHoverCards, expandCollections, getEditorText, setEditorText, view } from '../helpers';

const sidebar = (page: Page) => page.getByRole('complementary');
const shell = (page: Page) => page.getByTestId('mongo-shell');
const transcript = (page: Page) => shell(page).getByTestId('shell-transcript');
/** Monaco ends lines the OS's way: CRLF on Windows. */
const lf = (text: string) => text.replace(/\r\n/g, '\n');

/** Open a shell from the context menu of a collection, or of sales_db when no collection is given. */
async function openShell(page: Page, collection?: string): Promise<void> {
  if (collection) {
    await expandCollections(page, 'sales_db');
    await sidebar(page).getByText(collection, { exact: true }).click({ button: 'right' });
  } else {
    await sidebar(page).getByRole('button', { name: 'Database sales_db' }).click({ button: 'right' });
  }
  await page.getByRole('menuitem', { name: 'Open mongosh Shell' }).click();
  await dismissHoverCards(page);
}

/** Type a command into the shell's editor and run it. */
async function run(page: Page, command: string): Promise<void> {
  const button = shell(page).getByRole('button', { name: 'Run', exact: true });
  await expect(button).toBeEnabled();
  await setEditorText(page, shell(page), command);
  await button.click();
  await expect(button).toBeEnabled();
}

// On a saved connection: the backend runs mongosh only against a real server.
test.describe('mongosh shell', () => {
  test('opens on a collection and runs its opening query', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page, 'customers');

    // A find goes to the Data Viewer as documents.
    await expect(shell(page).getByRole('tab', { name: /Data Viewer/ })).toBeVisible();
    await expect(shell(page)).toContainText('Alice Smith');

    await shell(page).getByRole('tab', { name: 'Console' }).click();
    await expect(transcript(page)).toContainText('sales_db> db.customers.find({}).limit(50)');
    await expect(transcript(page)).toContainText('mongosh session attached');

    expect((await app.calls('start_mongosh_session'))[0].args).toMatchObject({ database: 'sales_db' });
    expect((await app.calls('run_mongosh_command')).map((call) => (call.args as { command: string }).command)).toEqual([
      'db.customers.find({}).limit(50)',
    ]);
    expect((await app.calls('execute_mql_query')).at(-1)?.args).toMatchObject({ collection: 'customers', limit: 50 });
  });

  test('runs commands in the session', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page);

    // Opened on a database, the shell lists its collections.
    await expect(transcript(page)).toContainText('sales_db> show collections');
    await expect(transcript(page)).toContainText('transactions');

    await run(page, 'use user_analytics');
    await expect(transcript(page)).toContainText('switched to db user_analytics');

    await run(page, 'db.events.countDocuments()');
    await expect(transcript(page)).toContainText('user_analytics> db.events.countDocuments()');
    expect((await app.calls('count_documents')).at(-1)?.args).toMatchObject({ database: 'user_analytics', collection: 'events' });

    await run(page, 'print("hello from e2e")');
    await expect(transcript(page)).toContainText('hello from e2e');

    await run(page, 'nosuchthing');
    await expect(transcript(page)).toContainText('ReferenceError: nosuchthing is not defined');

    // help is answered by the app itself.
    const commandsBefore = (await app.calls('run_mongosh_command')).length;
    await run(page, 'help');
    expect(await app.calls('run_mongosh_command')).toHaveLength(commandsBefore);

    // More than one line runs as a script, not in the session.
    await run(page, 'print("first line")\nprint("second line")');
    await expect(transcript(page)).toContainText('second line');
    expect(await app.calls('run_mongosh_script')).toHaveLength(1);

    // A script prints nothing for a bare value, so each is sent wrapped to
    // print it, as the REPL would.
    await run(page, 'db.customers.countDocuments()\ndb.transactions.countDocuments()');
    const scripts = await app.calls('run_mongosh_script');
    const sent = (scripts[scripts.length - 1].args as { script: string }).script.split('\n');
    expect(sent).toHaveLength(2);
    for (const line of sent) expect(line).toMatch(/^\{ const __mqlensValue = \(db\.\w+\.countDocuments\(\)\); .*print\(__mqlensValue\); \}$/);
    // The fake runs each wrapped line as mongosh would, printing the value.
    await expect(transcript(page)).not.toContainText('ReferenceError: {');
  });

  test('cls clears the console', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page);
    await expect(transcript(page)).toContainText('transactions');

    await run(page, 'print("before clearing")');
    await expect(transcript(page)).toContainText('before clearing');
    await run(page, 'cls');
    await expect(transcript(page)).not.toContainText('before clearing', { timeout: 5_000 });
  });

  test('stops a command that won\'t finish by restarting the session', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page);
    await expect(transcript(page)).toContainText('transactions');

    await setEditorText(page, shell(page), 'sleep(600000)');
    await shell(page).getByRole('button', { name: 'Run', exact: true }).click();
    await shell(page).getByTestId('shell-stop-command').click();

    await expect(transcript(page)).toContainText('Command stopped.');
    await expect.poll(async () => (await app.calls('start_mongosh_session')).length).toBe(2);
    expect((await app.calls('stop_mongosh_session'))[0].args).toMatchObject({ sessionId: 'mongosh-1' });

    // The new session answers.
    await run(page, 'db');
    await expect(transcript(page)).toContainText('sales_db> db');
  });

  test('restarts the session on request', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page);
    await expect(transcript(page)).toContainText('transactions');

    await shell(page).getByTestId('shell-restart-session').click();
    await expect.poll(async () => (await app.calls('start_mongosh_session')).length).toBe(2);
    await expect(shell(page)).toBeVisible();
    await run(page, 'print("after restart")');
    await expect(transcript(page)).toContainText('after restart');
  });

  test('without mongosh, offers the binary it found and starts once it\'s chosen', async ({ app, page }) => {
    await connectStaging(app, page, { mongosh: { available: false } });
    await openShell(page);

    const gate = page.getByTestId('shell-session-gate');
    await expect(gate).toContainText('requires mongosh');
    await expect(gate.getByTestId('shell-detected-mongosh')).toContainText('2.3.2');
    await gate.getByTestId('shell-use-detected-btn').click();

    await expect(transcript(page)).toContainText('transactions');
    const patches = await app.calls('patch_app_settings');
    expect(patches.at(-1)?.args).toEqual({ patch: { mongosh_path: '/usr/local/bin/mongosh' } });
  });

  test('without mongosh, retries and takes a binary picked from disk', async ({ app, page }) => {
    await connectStaging(app, page, {
      mongosh: { available: false, detection: null, binaries: ['/opt/mongosh/bin/mongosh'] },
      dialog: { open: '/opt/mongosh/bin/mongosh' },
    });
    await openShell(page);

    const gate = page.getByTestId('shell-session-gate');
    await expect(gate).toContainText('requires mongosh');
    await expect(gate.getByTestId('shell-detected-mongosh')).toHaveCount(0);

    await gate.getByTestId('gate-retry').click();
    await expect.poll(async () => (await app.calls('start_mongosh_session')).length).toBe(2);
    await expect(gate).toContainText('requires mongosh');

    await gate.getByTestId('shell-browse-mongosh-btn').click();
    await expect(transcript(page)).toContainText('transactions');
    expect((await app.calls('start_mongosh_session')).at(-1)?.args).toMatchObject({ mongoshPath: '/opt/mongosh/bin/mongosh' });
  });

  test('Up and Down at the editor\'s edges recall earlier runs', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page);
    await expect(transcript(page)).toContainText('transactions');

    await run(page, 'print("one")');
    await run(page, 'use user_analytics');
    await run(page, 'print("two")\nprint("three")');
    const recorded = (await app.calls('record_shell_history')).map((call) => call.args as { entry: { text: string; db: string } });
    expect(recorded.map((r) => [r.entry.text, r.entry.db])).toEqual([
      ['show collections', 'sales_db'],
      ['print("one")', 'sales_db'],
      ['use user_analytics', 'sales_db'],
      ['print("two")\nprint("three")', 'user_analytics'],
    ]);

    // setEditorText leaves the cursor at the start: the first line.
    await setEditorText(page, shell(page), 'my draft');
    const editor = () => getEditorText(page, shell(page)).then(lf);
    await page.keyboard.press('ArrowUp');
    await expect.poll(editor).toBe('print("two")\nprint("three")');
    // Recalled at its first line, so Up goes on to the one before.
    await page.keyboard.press('ArrowUp');
    await expect.poll(editor).toBe('use user_analytics');
    await page.keyboard.press('ArrowDown');
    await expect.poll(editor).toBe('print("two")\nprint("three")');
    // Off the edge lines the keys move the cursor: Down left it on the last
    // line, so Up goes to the first, and Down back to the last.
    await page.keyboard.press('ArrowUp');
    await page.keyboard.press('ArrowDown');
    await expect.poll(editor).toBe('print("two")\nprint("three")');
    await page.keyboard.press('ArrowDown');
    await expect.poll(editor).toBe('my draft');
    // Past the draft, and past the oldest entry, the keys just move the cursor.
    await page.keyboard.press('ArrowDown');
    await expect.poll(editor).toBe('my draft');
    for (let i = 0; i < 5; i += 1) await page.keyboard.press('ArrowUp');
    await expect.poll(editor).toBe('show collections');

    // A run is recalled straight after.
    await run(page, 'print("four")');
    await setEditorText(page, shell(page), '');
    await page.keyboard.press('ArrowUp');
    await expect.poll(editor).toBe('print("four")');

    // Down leaves the cursor at the very end of a multi-line run, CRLF or not.
    await page.keyboard.press('ArrowUp');
    await page.keyboard.press('ArrowUp');
    await expect.poll(editor).toBe('use user_analytics');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.type('Z');
    await expect.poll(editor).toBe('print("two")\nprint("three")Z');
  });

  // The editor wraps long lines (#615 review).
  test('Up on a lower row of a wrapped first line moves up a row, not to history', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page);
    await expect(transcript(page)).toContainText('transactions');
    await run(page, 'print("earlier")');
    const long = `print("${'x'.repeat(600)}")`;
    await run(page, long);

    await setEditorText(page, shell(page), `${long}\nprint("end")`);
    const editor = () => getEditorText(page, shell(page)).then(lf);
    // From the first row of line 1 to its second: Down stays on line 1.
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('ArrowUp');
    await page.keyboard.type('Z');
    await expect.poll(editor).toBe(`Z${long}\nprint("end")`);
    // On the top row, Up recalls, and a recalled run that wraps leaves the
    // cursor on its top row, so Up goes on.
    await page.keyboard.press('ArrowUp');
    await expect.poll(editor).toBe(long);
    await page.keyboard.press('ArrowUp');
    await expect.poll(editor).toBe('print("earlier")');
  });

  test('Up goes on from the recalled run after another shell records one', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page);
    await expect(transcript(page)).toContainText('transactions');
    await run(page, 'print("a")');
    await run(page, 'print("b")');
    await setEditorText(page, shell(page), '');
    await page.keyboard.press('ArrowUp');
    const editor = () => getEditorText(page, view(page).getByTestId('mongo-shell')).then(lf);
    await expect.poll(editor).toBe('print("b")');

    // The second shell records its opening query in front of print("b").
    await openShell(page, 'customers');
    await expect(view(page).getByTestId('mongo-shell')).toContainText('Alice Smith');
    await page.getByTestId('workspace-tab-strip').getByText('mongosh: sales_db', { exact: true }).click();
    // Opening the list reads the history again.
    await view(page).getByTestId('shell-history-toggle').click();
    await expect(page.getByTestId('shell-history-entry')).toHaveCount(4);
    await page.keyboard.press('Escape');
    await view(page).locator('.view-line').first().click();
    await page.keyboard.press('ArrowUp');
    await expect.poll(editor).toBe('print("a")');
  });

  test('Up in an open suggestion list picks a suggestion, not a history entry', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page);
    await expect(transcript(page)).toContainText('transactions');

    await setEditorText(page, shell(page), '');
    await page.keyboard.type('db.cus', { delay: 50 });
    await expect(shell(page).locator('.suggest-widget')).toContainText('customers');
    await page.keyboard.press('ArrowUp');
    await expect.poll(() => getEditorText(page, shell(page))).toBe('db.cus');
  });

  test('never records a line that could hold a password', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page);
    await expect(transcript(page)).toContainText('transactions');

    await run(page, 'db.createUser({\n  user: "app",\n  pwd: "s3cret",\n  roles: []\n})');
    await run(page, 'db.auth("admin", passwordPrompt())');
    await run(page, 'print("safe")');
    const texts = (await app.calls('record_shell_history')).map((call) => (call.args as { entry: { text: string } }).entry.text);
    expect(texts).toEqual(['show collections', 'print("safe")']);
    expect(JSON.stringify(await app.calls('record_shell_history'))).not.toContain('s3cret');

    await setEditorText(page, shell(page), '');
    await page.keyboard.press('ArrowUp');
    await expect.poll(() => getEditorText(page, shell(page))).toBe('print("safe")');
  });

  test('the history list filters past runs, and puts one back in the editor of another shell', async ({ app, page }) => {
    await connectStaging(app, page);
    await openShell(page);
    await expect(transcript(page)).toContainText('transactions');
    await run(page, 'print("alpha")');
    await run(page, 'db.customers.countDocuments()');

    // A second shell on the same connection reads the history back.
    await openShell(page, 'customers');
    const second = view(page).getByTestId('mongo-shell');
    await expect(second).toContainText('Alice Smith');
    await setEditorText(page, second, 'print("kept")\n');
    // To the empty last line. Off the last line, Down only moves the cursor.
    await page.keyboard.press('ArrowDown');

    const list = page.getByTestId('shell-history-list');
    await second.getByTestId('shell-history-toggle').click();
    await expect(list).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(list).toHaveCount(0);
    await second.getByTestId('shell-history-toggle').click();
    await expect(list.getByTestId('shell-history-entry')).toHaveCount(4);
    await expect(list.getByTestId('shell-history-entry').first()).toContainText('db.customers.find({}).limit(50)');
    await expect(list.getByTestId('shell-history-entry').first()).toContainText('sales_db');

    await list.getByRole('textbox').fill('ALPHA');
    await expect(list.getByTestId('shell-history-entry')).toHaveCount(1);
    await list.getByRole('textbox').fill('nothing like it');
    await expect(list).toContainText('No matching runs');
    await list.getByRole('textbox').fill('count');
    await list.getByTestId('shell-history-entry').click();
    await expect(list).toHaveCount(0);

    // Inserted at the cursor, leaving the rest of the script alone.
    await expect.poll(() => getEditorText(page, second).then(lf)).toBe('print("kept")\ndb.customers.countDocuments()');
  });

  test('suggests collection names after db.', async ({ page, app }) => {
    await connectStaging(app, page);
    await openShell(page);
    await expect(transcript(page)).toContainText('transactions');

    await setEditorText(page, shell(page), '');
    // The list is virtualized: only its first rows are drawn. Typing on narrows it
    // to the collection, so the check doesn't depend on where it sorts.
    await page.keyboard.type('db.cus', { delay: 50 });
    await expect(shell(page).locator('.suggest-widget')).toContainText('customers');
  });
});
