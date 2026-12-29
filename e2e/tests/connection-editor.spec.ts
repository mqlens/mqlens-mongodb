import type { Page } from '@playwright/test';
import { test, expect } from '../fixtures';
import { callFrom, openFoldedTab } from '../helpers';
import { SAMPLE_SERVER } from '../harness/seed';

/** Quick Start → Connection Manager. */
async function openManager(page: Page): Promise<void> {
  await page.getByRole('button', { name: 'New connection', exact: true }).first().click();
  await expect(page.getByRole('button', { name: 'New...', exact: true })).toBeVisible();
}

/** Pick an option from the Radix select currently showing `current`. */
async function chooseIn(page: Page, current: string, option: string): Promise<void> {
  await page.getByRole('combobox').filter({ hasText: current }).click();
  await page.getByRole('option', { name: option, exact: true }).click();
}

const editorTab = (page: Page, name: string) => page.getByRole('button', { name, exact: true });

test.describe('Connection editor', () => {
  test('saves authentication, TLS and SSH settings with the profile', async ({ app, page }) => {
    await app.open({ dialog: { open: '/certs/staging-ca.pem' } });
    await openManager(page);
    await page.getByRole('button', { name: 'New...', exact: true }).click();
    await page.getByTestId('enter-manually').click();
    await page.getByLabel('Display Name').fill('Staging (secured)');
    await page.getByTestId('host-list').fill('staging.example:27017');

    await editorTab(page, 'Authentication').click();
    await chooseIn(page, 'None (Guest Access)', 'SCRAM-SHA-256 (Default)');
    await page.getByPlaceholder('admin').nth(0).fill('reporter');
    await page.getByPlaceholder('admin').nth(1).fill('reports');
    await page.getByPlaceholder('••••••••').fill('hunter2');

    await openFoldedTab(page, 'TLS / SSL');
    await page.getByLabel('Use TLS/SSL to connect').check();
    await page.getByLabel('Use own CA file').check();
    await page.getByTestId('ca-file-browse').click();
    await expect(page.getByPlaceholder('/path/to/ca.pem')).toHaveValue('/certs/staging-ca.pem');
    await page.getByLabel('Allow invalid hostnames').check();

    await openFoldedTab(page, 'SSH Tunnel');
    await page.getByLabel('Enable SSH Tunnel Proxy Gateway').check();
    await page.getByPlaceholder('ssh.server.com').fill('bastion.example');
    await page.getByPlaceholder('deploy').fill('deploy');
    await page.getByTestId('ssh-auth-select').click();
    await page.getByRole('option', { name: 'SSH Agent', exact: true }).click();
    await expect(page.getByTestId('ssh-agent-note')).toBeVisible();

    const saved = await callFrom(app, 'save_connection_profile', () =>
      page.getByRole('button', { name: 'Save', exact: true }).click(),
    );
    const profile = saved.profile as { name: string; uri: string };
    expect(profile.name).toBe('Staging (secured)');
    expect(profile.uri).toContain('reporter:hunter2@staging.example:27017');
    expect(profile.uri).toContain('authSource=reports');
    expect(profile.uri).toContain('authMechanism=SCRAM-SHA-256');
    expect(profile.uri).toContain('tls=true');
    expect(profile.uri).toContain(`tlsCAFile=${encodeURIComponent('/certs/staging-ca.pem')}`);
    expect(JSON.stringify(profile)).toContain('bastion.example');
  });

  test('imports several pasted URIs as saved profiles', async ({ app, page }) => {
    await app.open();
    await openManager(page);

    // The import menu sits at the foot of the editor's Server tab.
    await page.getByRole('button', { name: 'New...', exact: true }).click();
    await page.getByTestId('import-uri-btn').click();
    await page.getByTestId('import-paste-manually').click();
    await page.getByTestId('dialog-input').fill('# Production\nmongodb://prod.example:27017\n\n# Development\nmongodb://dev.example:27017');
    await page.getByTestId('dialog-confirm').click();
    // Several URIs: confirm creating a profile for each.
    await page.getByTestId('dialog-confirm').click();

    await expect.poll(async () => (await app.calls('save_connection_profile')).length).toBe(2);
    const names = (await app.calls('save_connection_profile')).map((call) => (call.args as { profile: { name: string } }).profile.name);
    expect(names).toEqual(['Production', 'Development']);
  });

  test('imports a URI from a file into a new connection', async ({ app, page }) => {
    await app.open({ dialog: { open: '/exports/reporting.txt' }, files: { '/exports/reporting.txt': 'mongodb://reporting.example:27018/sales_db' } });
    await openManager(page);

    // The import menu sits at the foot of the editor's Server tab.
    await page.getByRole('button', { name: 'New...', exact: true }).click();
    await page.getByTestId('import-uri-btn').click();
    await page.getByTestId('import-from-file').click();
    await expect(page.getByRole('heading', { name: 'New Connection' })).toBeVisible();
    await expect(page.getByTestId('host-list')).toHaveValue(/reporting\.example:27018/);
  });

  test('exports every saved URI, with passwords only when asked', async ({ app, page }) => {
    await app.open({
      profiles: [
        { id: 'p-reporting', name: 'Reporting', uri: 'mongodb://reporter:hunter2@reporting.example:27017/?authSource=admin' },
        {
          id: 'p-tunnel',
          name: 'Tunnel',
          uri: 'mongodb://10.0.0.5:27017',
          ssh: { enabled: true, host: 'bastion.example', port: 22, user: 'ops', auth: { type: 'password', password: 'tunnel-pw' } },
        },
      ],
    });
    await openManager(page);

    await page.getByTestId('export-all-uris-btn').click();
    const dialog = page.getByTestId('export-uri-dialog');
    const preview = dialog.getByTestId('export-uri-preview');
    await expect(preview).toContainText('reporting.example:27017');
    await expect(preview).not.toContainText('hunter2');
    // The tunnel goes too, its password only where URI passwords do.
    await expect(preview).toContainText('bastion.example');
    await expect(preview).not.toContainText('tunnel-pw');

    await dialog.getByTestId('export-include-password').click();
    await expect(preview).toContainText('hunter2');
    await expect(preview).toContainText('tunnel-pw');
  });

  test('folds the tabs most connections never need, and shows what is set in them', async ({ app, page }) => {
    await app.open({
      profiles: [
        {
          id: 'tunneled',
          name: 'Tunneled',
          uri: 'mongodb://db.internal:27017/?tls=true&retryWrites=false',
          ssh: { enabled: true, host: 'bastion.example', port: 22, user: 'ops', auth: { type: 'agent' } },
        },
      ],
    });
    await openManager(page);
    await page.getByRole('button', { name: 'New...', exact: true }).click();
    await page.getByTestId('enter-manually').click();
    const advanced = editorTab(page, 'Advanced');
    await expect(advanced).toHaveAttribute('aria-expanded', 'false');
    await expect(editorTab(page, 'SSH Tunnel')).toHaveCount(0);
    await expect(page.getByTestId('advanced-in-use')).toHaveCount(0);
    await page.getByRole('button', { name: 'Cancel', exact: true }).click();

    // A profile that uses them opens unfolded, with each one marked.
    await page.getByRole('row').filter({ hasText: 'Tunneled' }).click();
    await page.getByRole('button', { name: 'Edit', exact: true }).click();
    await expect(editorTab(page, 'SSH Tunnel')).toHaveAttribute('title', 'In use');
    await expect(editorTab(page, 'Proxy')).not.toHaveAttribute('title');
    await editorTab(page, 'SSH Tunnel').click();
    await expect(page.getByPlaceholder('ssh.server.com')).toHaveValue('bastion.example');

    await advanced.click();
    await expect(page.getByTestId('advanced-in-use')).toHaveText('TLS / SSL, SSH Tunnel, Driver Options');
    await expect(page.getByTestId('host-list')).toHaveValue('db.internal:27017');
  });

  test('saves the write and transport options set under Driver Options', async ({ app, page }) => {
    await app.open();
    await openManager(page);
    await page.getByRole('button', { name: 'New...', exact: true }).click();
    await page.getByTestId('enter-manually').click();
    await page.getByLabel('Display Name').fill('Tuned');
    await page.getByTestId('host-list').fill('tuned.example:27017');

    await openFoldedTab(page, 'Driver Options');
    await page.getByRole('combobox', { name: 'BSON Compression' }).click();
    await page.getByRole('option', { name: 'Snappy', exact: true }).click();
    await page.getByLabel(/^Load balanced/).check();
    await page.getByTestId('retry-writes-select').click();
    await page.getByRole('option', { name: 'Off', exact: true }).click();
    await page.getByTestId('journal-select').click();
    await page.getByRole('option', { name: 'On', exact: true }).click();
    await page.getByLabel('Write concern (w)').fill('majority');
    await page.getByLabel('Write timeout (ms)').fill('2500');
    await page.getByLabel('Additional URI options').fill('maxStalenessSeconds=120');

    const saved = await callFrom(app, 'save_connection_profile', () =>
      page.getByRole('button', { name: 'Save', exact: true }).click(),
    );
    const uri = (saved.profile as { uri: string }).uri;
    for (const option of ['compressors=snappy', 'loadBalanced=true', 'retryWrites=false', 'journal=true', 'w=majority', 'wtimeoutMS=2500', 'maxStalenessSeconds=120']) {
      expect(uri).toContain(option);
    }
  });
});

test.describe('Replica set members', () => {
  const REPLICA_SET = {
    isReplicaSet: true,
    clusterType: 'replicaSet',
    set: 'rs-prod',
    myStateStr: 'PRIMARY',
    mongoVersion: '7.0.5',
    members: [{ name: 'seed.example:27017' }, { name: 'second.example:27018' }],
  };

  test('discovers the set name and members from one seed, then saves them', async ({ app, page }) => {
    await app.open({ servers: { 'mongodb://seed.example:27017': SAMPLE_SERVER }, monitoring: { replSet: REPLICA_SET } });
    await openManager(page);
    await page.getByRole('button', { name: 'New...', exact: true }).click();
    await page.getByTestId('enter-manually').click();
    await page.getByLabel('Display Name').fill('Prod set');
    await chooseIn(page, 'Standalone / Direct', 'Replica Set');
    await page.getByTestId('member-host-0').fill('seed.example');
    await page.getByTestId('discover-members-btn').click();

    await expect(page.getByTestId('member-host-1')).toHaveValue('second.example');
    await expect(page.getByTestId('member-port-1')).toHaveValue('27018');
    await expect(page.getByLabel('Replica Set Name')).toHaveValue('rs-prod');

    await page.getByRole('button', { name: 'Save', exact: true }).click();
    await expect.poll(() => app.calls('save_connection_profile')).toHaveLength(1);
    const [save] = await app.calls('save_connection_profile');
    const { uri } = (save.args as { profile: { uri: string } }).profile;
    expect(uri).toMatch(/^mongodb:\/\/seed\.example:27017,second\.example:27018[/?]/);
    expect(uri).toContain('replicaSet=rs-prod');
  });

  test('explains when the seed is not in a replica set', async ({ app, page }) => {
    await app.open({ servers: { 'mongodb://seed.example:27017': SAMPLE_SERVER } });
    await openManager(page);
    await page.getByRole('button', { name: 'New...', exact: true }).click();
    await page.getByTestId('enter-manually').click();
    await chooseIn(page, 'Standalone / Direct', 'Replica Set');
    await page.getByTestId('member-host-0').fill('seed.example');
    await page.getByTestId('discover-members-btn').click();
    await expect(page.getByTestId('discover-note')).toContainText('not a replica set member');

    await page.getByTestId('member-host-0').fill('nobody.example');
    await page.getByTestId('discover-members-btn').click();
    await expect(page.getByTestId('discover-note')).toContainText('no server answers');
  });
});
