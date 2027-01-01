import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { ReactElement } from 'react';
import { render as rtlRender, screen, fireEvent, waitFor, act, within } from '@testing-library/react';
import {
  textToHosts,
  ConnectionManager,
  buildUri,
  buildSshConfig,
  buildOidcConfig,
  isOidcUri,
  parseUriIntoFields,
  summarizeConnectionError,
  suggestConnectionName,
} from '../ConnectionManager';
import { DialogProvider } from '../dialogs/DialogProvider';
import { stripUriSecrets } from '../../lib/connection';
import enErrors from '../../locales/en/errors.json';

// ConnectionManager now uses the in-app dialog system, so it must render inside a provider.
const render = (ui: ReactElement) => rtlRender(<DialogProvider>{ui}</DialogProvider>);

/** A tab under Advanced, unfolding that first when it is folded. */
function foldedTab(name: string) {
  const advanced = screen.getByRole('button', { name: 'Advanced' });
  if (advanced.getAttribute('aria-expanded') === 'false') fireEvent.click(advanced);
  return screen.getByRole('button', { name });
}

async function pickSelectOption(testId: string, optionName: RegExp | string) {
  fireEvent.click(screen.getByTestId(testId));
  fireEvent.click(await screen.findByRole('option', { name: optionName }));
}

// Mock Tauri invoke function
const mockInvoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: any[]) => mockInvoke(...args),
  // Minimal Channel stub: the producer side calls `.onmessage(update)`.
  Channel: class {
    onmessage: ((m: any) => void) | null = null;
    send(m: any) {
      this.onmessage?.(m);
    }
  },
}));

// File dialogs and text-file IO used by URI import/export.
const mockOpenDialog = vi.fn();
const mockSaveDialog = vi.fn();
vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: (...args: any[]) => mockOpenDialog(...args),
  save: (...args: any[]) => mockSaveDialog(...args),
}));
const mockReadTextFile = vi.fn();
const mockWriteTextFile = vi.fn();
vi.mock('@tauri-apps/plugin-fs', () => ({
  readTextFile: (...args: any[]) => mockReadTextFile(...args),
  writeTextFile: (...args: any[]) => mockWriteTextFile(...args),
}));

const baseConn = {
  topology: 'standalone',
  hosts: [{ host: 'db.example.com', port: '27017' }],
  replicaSetName: '',
  directConnection: true,
  uri: 'mongodb://localhost:27017',
  authMethod: 'none',
  authUser: '',
  authPass: '',
  authDb: 'admin',
  tlsMode: 'off',
  tlsCa: '',
  tlsClientCert: '',
  tlsClientKey: '',
  tlsAllowInvalidHosts: false,
  tlsAllowInvalidCerts: false,
  readPreference: 'primary',
  compression: 'none',
  appName: '',
  defaultDb: '',
} as any;

// ConnectionErrorSummary is a discriminated union (summaryKey+hintKey for
// known causes, bare summaryText for the untranslated raw-error fallback) so
// the untranslatable branch stays honest at the type level. These narrow it
// for assertions without weakening that guarantee in the production code.
const summaryKeyOf = (info: ReturnType<typeof summarizeConnectionError>) =>
  'summaryKey' in info ? info.summaryKey : undefined;
const hintKeyOf = (info: ReturnType<typeof summarizeConnectionError>) =>
  'hintKey' in info ? info.hintKey : undefined;
const summaryTextOf = (info: ReturnType<typeof summarizeConnectionError>) =>
  'summaryText' in info ? info.summaryText : undefined;

describe('summarizeConnectionError', () => {
  it('reports a TLS trust problem buried inside a server-selection timeout', () => {
    const raw = 'Kind: Server selection timeout: No available servers. Topology: { Servers: [ { Address: 1.2.3.4:27017, Type: Unknown, Error: Kind: I/O error: invalid peer certificate: UnknownIssuer } ] }';
    const info = summarizeConnectionError(raw);
    expect(summaryKeyOf(info)).toBe('errors:conn.tlsNotTrusted');
    expect(hintKeyOf(info)).toBe('errors:conn.tlsNotTrustedHint');
  });

  it('detects authentication failures', () => {
    expect(summaryKeyOf(summarizeConnectionError('Authentication failed. (18)'))).toBe('errors:conn.authFailed');
  });

  it('detects connection refused', () => {
    expect(summaryKeyOf(summarizeConnectionError('Kind: I/O error: Connection refused (os error 61)'))).toBe('errors:conn.refused');
  });

  it('falls back to a trimmed first line for unknown errors', () => {
    const info = summarizeConnectionError('Kind: some weird failure\nwith more lines');
    expect(summaryTextOf(info)).toBe('some weird failure');
    expect(summaryKeyOf(info)).toBeUndefined();
  });

  it('summarizes a bare server-selection timeout when no deeper cause is present', () => {
    expect(summaryKeyOf(summarizeConnectionError('Server selection timeout: No available servers')))
      .toBe('errors:conn.selectionTimeout');
    // #230: a pre-3.6 server drops the connection instead of reporting its
    // version, so the raw error is an I/O EOF nested in a selection timeout.
    // That must be named, not swallowed by the generic timeout message.
    const legacy = summarizeConnectionError(
      'Kind: Server selection timeout: No available servers. Topology: { Type: Single, Servers: [ { Address: localhost:12220, Type: Unknown, Error: Kind: I/O error: unexpected end of file, Labels: {"SystemOverloadedError"} } ] }',
    );
    expect(summaryKeyOf(legacy)).toBe('errors:conn.handshakeClosed');
    expect(hintKeyOf(legacy)).toBe('errors:conn.handshakeClosedHint');
    // And the English catalog must still carry the same wording users saw before.
    expect(enErrors.conn.handshakeClosed).toMatch(/closed the connection during handshake/i);
    expect(enErrors.conn.handshakeClosedHint).toMatch(/4\.2/);
    expect(enErrors.conn.handshakeClosedHint).toMatch(/TLS/i);
    // A plain selection timeout with no EOF still gets the generic message.
    expect(
      summaryKeyOf(summarizeConnectionError('Server selection timeout: No available servers')),
    ).toBe('errors:conn.selectionTimeout');
  });
});

describe('parseUriIntoFields (import → form)', () => {
  it('extracts credentials, host/port, and default db into editable fields', () => {
    const f = parseUriIntoFields('mongodb://alice:s3cr3t@db.example.com:27018/shop?tls=true');
    expect(f.authUser).toBe('alice');
    expect(f.authPass).toBe('s3cr3t');
    expect(f.authMethod).toBe('scram-256');
    expect(f.tlsMode).toBe('system');
    expect(f.defaultDb).toBe('shop');
    expect(f.hosts).toEqual([{ host: 'db.example.com', port: '27018' }]);
    expect(f.topology).toBe('standalone');
  });

  // `;` separates options as `&` does, for the driver and the backend's
  // normaliser alike. Missing it dropped an OIDC mechanism on import, so the
  // editor rebuilt the URI with no authentication at all (PR #433 review).
  it('reads options separated by semicolons, the OIDC mechanism included', () => {
    const f = parseUriIntoFields(
      'mongodb+srv://cluster.example.com/?retryWrites=true;authMechanism=MONGODB-OIDC;authSource=$external',
    );
    expect(f.authMethod).toBe('oidc');

    const g = parseUriIntoFields('mongodb://h1:27017,h2:27018/?tls=true;replicaSet=rs0;tlsInsecure=true');
    expect(g.tlsMode).toBe('system');
    expect(g.replicaSetName).toBe('rs0');
    expect(g.tlsAllowInvalidCerts).toBe(true);
  });

  it('keeps a non-admin auth database instead of resetting it to admin (#349)', () => {
    // Reported bug: a SCRAM connection saved with its own authSource came back
    // showing `admin`, silently changing the authSource the connection used.
    const f = parseUriIntoFields(
      'mongodb://appuser:pw@db.example.com:27017/?authSource=reporting&authMechanism=SCRAM-SHA-256'
    );
    expect(f.authDb).toBe('reporting');
    expect(f.authUser).toBe('appuser');
    expect(f.authMethod).toBe('scram-256');
  });

  it('reads the auth database from the path when no authSource is given', () => {
    // MongoDB authenticates against the path database when authSource is
    // absent, so reporting `admin` would name a database this connection
    // does not use. The backend applies the same rule in strip_path_database.
    const f = parseUriIntoFields('mongodb://alice:pw@h:27017/shop');
    expect(f.authDb).toBe('shop');
  });

  it('prefers an explicit authSource over the path database', () => {
    const f = parseUriIntoFields('mongodb://alice:pw@h:27017/shop?authSource=reporting');
    expect(f.authDb).toBe('reporting');
  });

  it('falls back to admin when there is no authSource and no path database', () => {
    expect(parseUriIntoFields('mongodb://alice:pw@h:27017').authDb).toBe('admin');
    expect(parseUriIntoFields('mongodb://alice:pw@h:27017/').authDb).toBe('admin');
  });

  it('decodes a percent-encoded path database before using it as the auth source', () => {
    const f = parseUriIntoFields('mongodb://alice:pw@h:27017/my%20db');
    expect(f.authDb).toBe('my db');
  });

  it('does not put $external in the auth database field', () => {
    // buildUri writes $external from the mechanism, not from this field, so
    // showing it as the auth database would be wrong on the way back.
    const f = parseUriIntoFields('mongodb://h:27017/?authMechanism=MONGODB-X509&authSource=$external');
    expect(f.authDb).toBe('admin');
    expect(f.authMethod).toBe('x509');
  });

  it('restores the saved auth mechanism rather than assuming SCRAM-SHA-256', () => {
    expect(parseUriIntoFields('mongodb://u:p@h/?authMechanism=SCRAM-SHA-1').authMethod).toBe('scram-1');
    expect(parseUriIntoFields('mongodb://u:p@h/?authMechanism=PLAIN').authMethod).toBe('ldap');
    expect(parseUriIntoFields('mongodb://u:p@h/?authMechanism=GSSAPI').authMethod).toBe('kerberos');
    expect(parseUriIntoFields('mongodb://u:p@h/?authMechanism=MONGODB-AWS').authMethod).toBe('aws');
  });

  it('restores the mechanism properties that go with AWS and Kerberos', () => {
    const aws = parseUriIntoFields(
      'mongodb://k:s@h/?authMechanism=MONGODB-AWS&authMechanismProperties=AWS_SESSION_TOKEN%3Atok%3An'
    );
    expect(aws.awsSessionToken).toBe('tok:n');
    const krb = parseUriIntoFields(
      'mongodb://u@h/?authMechanism=GSSAPI&authMechanismProperties=SERVICE_NAME%3Amongodb'
    );
    expect(krb.kerberosServiceName).toBe('mongodb');
  });

  it('reads username-only credentials for a passwordless mechanism', () => {
    // buildUri emits `user@host` for X.509 and Kerberos; a credentials group
    // requiring a colon swallowed the principal into the hostname instead.
    const f = parseUriIntoFields('mongodb://user%40REALM@kdc.example.com:27017/?authMechanism=GSSAPI');
    expect(f.authUser).toBe('user@REALM');
    expect(f.authPass).toBe('');
    expect(f.authMethod).toBe('kerberos');
    expect(f.hosts).toEqual([{ host: 'kdc.example.com', port: '27017' }]);
  });

  it('does not mistake an @ in the query string for credentials', () => {
    const f = parseUriIntoFields('mongodb://h:27017/db?appName=a@b');
    expect(f.authUser).toBe('');
    expect(f.hosts).toEqual([{ host: 'h', port: '27017' }]);
  });

  it('splits multiple hosts and detects a replica set (with its name)', () => {
    const f = parseUriIntoFields('mongodb://h1:27017,h2:27017,h3:27017/?replicaSet=rs0');
    expect(f.hosts).toEqual([
      { host: 'h1', port: '27017' },
      { host: 'h2', port: '27017' },
      { host: 'h3', port: '27017' },
    ]);
    expect(f.topology).toBe('replicaSet');
    expect(f.replicaSetName).toBe('rs0');
    expect(f.protocol).toBe('mongodb');
  });

  it('detects a sharded cluster from multiple hosts without a replicaSet', () => {
    const f = parseUriIntoFields('mongodb://m1:27017,m2:27017/admin');
    expect(f.topology).toBe('sharded');
  });

  it('detects a direct/standalone connection from directConnection=true', () => {
    const f = parseUriIntoFields('mongodb://h1:27017,h2:27017/?directConnection=true');
    expect(f.topology).toBe('standalone');
    expect(f.directConnection).toBe(true);
  });

  it('maps TLS options (CA file, tlsInsecure) into the form', () => {
    const f = parseUriIntoFields('mongodb://h:27017/?tls=true&tlsCAFile=%2Fetc%2Fca.pem&tlsInsecure=true');
    expect(f.tlsMode).toBe('file');
    expect(f.tlsCa).toBe('/etc/ca.pem');
    expect(f.tlsAllowInvalidCerts).toBe(true);
    expect(f.tlsAllowInvalidHosts).toBe(true);
  });

  it('maps individual allow-invalid TLS flags', () => {
    const f = parseUriIntoFields('mongodb://h:27017/?tls=true&tlsAllowInvalidCertificates=true');
    expect(f.tlsMode).toBe('system');
    expect(f.tlsAllowInvalidCerts).toBe(true);
    expect(f.tlsAllowInvalidHosts).toBe(false);
  });

  it('detects mongodb+srv: protocol, port-less host, sharded topology', () => {
    const f = parseUriIntoFields('mongodb+srv://user:pw@cluster0.abcd.mongodb.net/app');
    expect(f.protocol).toBe('mongodb+srv');
    expect(f.hosts).toEqual([{ host: 'cluster0.abcd.mongodb.net', port: '' }]);
    expect(f.topology).toBe('sharded');
    expect(f.defaultDb).toBe('app');
  });

  it('handles a bare host with no credentials', () => {
    const f = parseUriIntoFields('mongodb://localhost:27017');
    expect(f.authUser).toBe('');
    expect(f.authMethod).toBe('none');
    expect(f.hosts).toEqual([{ host: 'localhost', port: '27017' }]);
  });

  it('decodes percent-encoded credentials', () => {
    const f = parseUriIntoFields('mongodb://user%40corp:p%40ss@localhost:27017/');
    expect(f.authUser).toBe('user@corp');
    expect(f.authPass).toBe('p@ss');
  });

  it('round-trips with buildUri back to a standalone form', () => {
    const f = parseUriIntoFields('mongodb://alice:s3cr3t@db.example.com:27018/shop');
    const uri = buildUri({ ...baseConn, ...f, authPass: f.authPass });
    expect(uri).toContain('db.example.com:27018');
    expect(uri).toContain('alice');
  });
});

describe('saving a connection and reopening it keeps its auth settings (#349)', () => {
  // The editor rebuilds its fields from the saved URI, so the round trip is
  // the behaviour that matters: what the user typed has to survive save →
  // reopen. It did not — a non-admin auth database came back as `admin`.
  const roundTrip = (state: Record<string, unknown>) =>
    parseUriIntoFields(buildUri({ ...baseConn, ...state }));

  it('keeps the auth database the user typed', () => {
    const reopened = roundTrip({
      authMethod: 'scram-256',
      authUser: 'adtimabox_cshub_ab_internal_stg',
      authPass: 'pw',
      authDb: 'adtimabox_cshub_ab_internal_stg',
    });
    expect(reopened.authDb).toBe('adtimabox_cshub_ab_internal_stg');
    expect(reopened.authUser).toBe('adtimabox_cshub_ab_internal_stg');
  });

  it('keeps a non-default auth mechanism', () => {
    const reopened = roundTrip({
      authMethod: 'scram-1',
      authUser: 'alice',
      authPass: 'pw',
      authDb: 'reporting',
    });
    expect(reopened.authMethod).toBe('scram-1');
    expect(reopened.authDb).toBe('reporting');
  });

  it('keeps an explicit admin auth source when the default database differs', () => {
    // Omitting it here would hand authentication to the path database on the
    // next save, while the form still showed admin.
    const uri = buildUri({
      ...baseConn,
      authMethod: 'scram-256',
      authUser: 'alice',
      authPass: 'pw',
      authDb: 'admin',
      defaultDb: 'shop',
    });
    expect(uri).toContain('authSource=admin');
    expect(parseUriIntoFields(uri).authDb).toBe('admin');
  });

  it('omits authSource when it would only repeat the path database', () => {
    const uri = buildUri({
      ...baseConn,
      authMethod: 'scram-256',
      authUser: 'alice',
      authPass: 'pw',
      authDb: 'shop',
      defaultDb: 'shop',
    });
    expect(uri).not.toContain('authSource');
    expect(parseUriIntoFields(uri).authDb).toBe('shop');
  });

  it('keeps a Kerberos principal and its service name', () => {
    const uri = buildUri({
      ...baseConn,
      authMethod: 'kerberos',
      authUser: 'user@REALM',
      kerberosServiceName: 'mongodb',
    });
    const reopened = parseUriIntoFields(uri);
    expect(reopened.authUser).toBe('user@REALM');
    expect(reopened.authMethod).toBe('kerberos');
    expect(reopened.kerberosServiceName).toBe('mongodb');
  });

  it('treats an encoded path database and its decoded auth source as one database', () => {
    // The path keeps its escapes while the auth database is held decoded, so
    // comparing them raw called the same database different and emitted a raw
    // `&` that started another query option.
    const parsed = parseUriIntoFields('mongodb://u:p@h:27017/sales%26ops');
    expect(parsed.authDb).toBe('sales&ops');
    const uri = buildUri({ ...baseConn, ...parsed });
    expect(uri).not.toContain('authSource');
    expect(uri).toContain('/sales%26ops');
    expect(parseUriIntoFields(uri).authDb).toBe('sales&ops');
  });

  it('percent-encodes an auth source that needs it', () => {
    const uri = buildUri({
      ...baseConn,
      authMethod: 'scram-256',
      authUser: 'alice',
      authPass: 'pw',
      authDb: 'sales&ops',
      defaultDb: 'shop',
    });
    expect(uri).toContain('authSource=sales%26ops');
    expect(parseUriIntoFields(uri).authDb).toBe('sales&ops');
  });

  it('leaves an admin auth database as admin', () => {
    const reopened = roundTrip({
      authMethod: 'scram-256',
      authUser: 'alice',
      authPass: 'pw',
      authDb: 'admin',
    });
    expect(reopened.authDb).toBe('admin');
  });
});

describe('buildUri protocol + topology', () => {
  it('emits a mongodb+srv:// scheme with port-less hosts', () => {
    const uri = buildUri({ ...baseConn, protocol: 'mongodb+srv', topology: 'sharded', hosts: [{ host: 'cluster0.abcd.mongodb.net', port: '' }] });
    expect(uri.startsWith('mongodb+srv://')).toBe(true);
    expect(uri).toContain('cluster0.abcd.mongodb.net');
    expect(uri).not.toContain(':27017');
    expect(uri).not.toContain('directConnection');
  });

  it('sharded topology joins the host list without a replicaSet param', () => {
    const uri = buildUri({ ...baseConn, topology: 'sharded', hosts: [{ host: 'm1', port: '27017' }, { host: 'm2', port: '27017' }] });
    expect(uri).toContain('m1:27017,m2:27017');
    expect(uri).not.toContain('replicaSet');
    expect(uri).not.toContain('directConnection');
  });

  it('only emits directConnection for a single-host standalone', () => {
    const single = buildUri({ ...baseConn, topology: 'standalone', directConnection: true, hosts: [{ host: 'h1', port: '27017' }] });
    expect(single).toContain('directConnection=true');
    const multi = buildUri({ ...baseConn, topology: 'standalone', directConnection: true, hosts: [{ host: 'h1', port: '27017' }, { host: 'h2', port: '27017' }] });
    expect(multi).not.toContain('directConnection');
  });
});

describe('buildUri TLS handling (C8)', () => {
  it('adds tlsCAFile when TLS mode is "file" and a CA path is set', () => {
    const uri = buildUri({ ...baseConn, tlsMode: 'file', tlsCa: '/etc/ssl/ca.pem' });
    expect(uri).toContain('tls=true');
    expect(uri).toContain('tlsCAFile=%2Fetc%2Fssl%2Fca.pem');
  });

  it('emits tls=true without a CA file for system mode', () => {
    const uri = buildUri({ ...baseConn, tlsMode: 'system' });
    expect(uri).toContain('tls=true');
    expect(uri).not.toContain('tlsCAFile');
  });

  it('omits TLS params entirely when TLS is off', () => {
    const uri = buildUri({ ...baseConn, tlsMode: 'off', tlsCa: '/etc/ssl/ca.pem' });
    expect(uri).not.toContain('tls=true');
    expect(uri).not.toContain('tlsCAFile');
  });

  it('only disables validation when the explicit toggles are set (H8)', () => {
    const off = buildUri({ ...baseConn, tlsMode: 'system' });
    expect(off).not.toContain('tlsAllowInvalidCertificates');
    expect(off).not.toContain('tlsAllowInvalidHostnames');

    const on = buildUri({
      ...baseConn,
      tlsMode: 'system',
      tlsAllowInvalidCerts: true,
      tlsAllowInvalidHosts: true,
    });
    expect(on).toContain('tlsAllowInvalidCertificates=true');
    expect(on).toContain('tlsAllowInvalidHostnames=true');
  });
});

describe('buildUri timeouts + proxy (M2)', () => {
  it('emits connectTimeoutMS and serverSelectionTimeoutMS from the fields', () => {
    const uri = buildUri({ ...baseConn, connectTimeout: '8000', serverSelectionTimeout: '12000' });
    expect(uri).toContain('connectTimeoutMS=8000');
    expect(uri).toContain('serverSelectionTimeoutMS=12000');
  });

  it('emits SOCKS5 proxy params (host/port/user/pass) when proxy is enabled', () => {
    const uri = buildUri({
      ...baseConn,
      proxyEnabled: true,
      proxyType: 'socks5',
      proxyHost: 'proxy.internal',
      proxyPort: '1085',
      proxyUser: 'pu',
      proxyPass: 'p@ss',
    });
    expect(uri).toContain('proxyHost=proxy.internal');
    expect(uri).toContain('proxyPort=1085');
    expect(uri).toContain('proxyUsername=pu');
    expect(uri).toContain('proxyPassword=p%40ss');
  });

  it('defaults the proxy port to 1080 when blank', () => {
    const uri = buildUri({
      ...baseConn,
      proxyEnabled: true,
      proxyHost: 'proxy.internal',
      proxyPort: '',
    });
    expect(uri).toContain('proxyPort=1080');
  });

  it('omits proxy params when proxy is disabled or host missing', () => {
    const disabled = buildUri({ ...baseConn, proxyEnabled: false, proxyHost: 'proxy.internal' });
    expect(disabled).not.toContain('proxyHost');
    const noHost = buildUri({ ...baseConn, proxyEnabled: true, proxyHost: '' });
    expect(noHost).not.toContain('proxyHost');
  });
});

describe('buildUri external auth mechanisms (M5)', () => {
  it('x509: MONGODB-X509 + authSource=$external, username optional', () => {
    const withUser = buildUri({ ...baseConn, authMethod: 'x509', authUser: 'CN=client' });
    expect(withUser).toContain('authMechanism=MONGODB-X509');
    expect(withUser).toContain('authSource=$external');
    expect(withUser).toContain('@'); // username present in authority

    const noUser = buildUri({ ...baseConn, authMethod: 'x509', authUser: '' });
    expect(noUser).toContain('authMechanism=MONGODB-X509');
    expect(noUser).toContain('authSource=$external');
    expect(noUser).not.toContain('@'); // username derived from cert
  });

  it('aws: MONGODB-AWS + $external + creds; session token only when set', () => {
    const base = { ...baseConn, authMethod: 'aws', authUser: 'AKIA', authPass: 'secret' };
    const noToken = buildUri(base);
    expect(noToken).toContain('authMechanism=MONGODB-AWS');
    expect(noToken).toContain('authSource=$external');
    expect(noToken).toContain('AKIA:secret@');
    expect(noToken).not.toContain('AWS_SESSION_TOKEN');

    const withToken = buildUri({ ...base, awsSessionToken: 'tok/123' });
    expect(withToken).toContain('authMechanismProperties=AWS_SESSION_TOKEN:tok%2F123');
  });

  it('kerberos: GSSAPI + $external; service name only when set; no password', () => {
    const base = { ...baseConn, authMethod: 'kerberos', authUser: 'user@REALM', authPass: 'ignored' };
    const noSvc = buildUri(base);
    expect(noSvc).toContain('authMechanism=GSSAPI');
    expect(noSvc).toContain('authSource=$external');
    expect(noSvc).not.toContain(':ignored'); // GSSAPI uses a ticket, not a password
    expect(noSvc).not.toContain('SERVICE_NAME');

    const withSvc = buildUri({ ...base, kerberosServiceName: 'mongo-svc' });
    expect(withSvc).toContain('authMechanismProperties=SERVICE_NAME:mongo-svc');
  });

  it('ldap: PLAIN + $external + username/password', () => {
    const uri = buildUri({ ...baseConn, authMethod: 'ldap', authUser: 'lu', authPass: 'lp' });
    expect(uri).toContain('authMechanism=PLAIN');
    expect(uri).toContain('authSource=$external');
    expect(uri).toContain('lu:lp@');
  });

  it('scram still uses authSource=<authDb>, never $external (regression)', () => {
    const uri = buildUri({
      ...baseConn,
      authMethod: 'scram-256',
      authUser: 'admin',
      authPass: 'pw',
      authDb: 'myauthdb',
    });
    expect(uri).toContain('authSource=myauthdb');
    expect(uri).not.toContain('$external');
  });
});

describe('buildSshConfig (C7)', () => {
  const sshBase = {
    ...baseConn,
    sshEnabled: false,
    sshHost: '',
    sshPort: '22',
    sshUser: '',
    sshAuth: 'key',
    sshKey: '',
    sshPass: '',
  } as any;

  it('returns null when SSH is disabled', () => {
    expect(buildSshConfig({ ...sshBase, sshEnabled: false })).toBeNull();
  });

  it('builds a key-auth config with passphrase', () => {
    const cfg = buildSshConfig({
      ...sshBase,
      sshEnabled: true,
      sshHost: 'bastion.example.com',
      sshPort: '2222',
      sshUser: 'deploy',
      sshAuth: 'key',
      sshKey: '~/.ssh/id_ed25519',
      sshPass: 'secret',
    });
    expect(cfg).toEqual({
      enabled: true,
      host: 'bastion.example.com',
      port: 2222,
      user: 'deploy',
      auth: { type: 'key', path: '~/.ssh/id_ed25519', passphrase: 'secret' },
    });
  });

  it('builds a password-auth config', () => {
    const cfg = buildSshConfig({
      ...sshBase,
      sshEnabled: true,
      sshHost: 'h',
      sshUser: 'u',
      sshAuth: 'password',
      sshPass: 'pw',
    });
    expect(cfg?.auth).toEqual({ type: 'password', password: 'pw' });
  });

  it('builds an agent-auth config without any secret material', () => {
    const cfg = buildSshConfig({
      ...sshBase,
      sshEnabled: true,
      sshHost: 'h',
      sshUser: 'u',
      sshAuth: 'agent',
      sshKey: '~/.ssh/id_ed25519', // stale form state must not leak into the config
      sshPass: 'leftover',
    });
    expect(cfg?.auth).toEqual({ type: 'agent' });
  });
});

describe('SSH agent auth in the editor (issue #130)', () => {
  const agentProfile = {
    id: 'p-agent',
    name: 'Bastion',
    uri: 'mongodb://db.internal:27017',
    ssh: { enabled: true, host: 'jump.example.com', port: 22, user: 'ops', auth: { type: 'agent' } },
    color_tag: null,
  };

  const renderWithProfiles = (profiles: any[], onSave: (p: any) => void = () => {}) => {
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(profiles);
      if (cmd === 'save_connection_profile') {
        onSave(args.profile);
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
  };

  const openSshTab = async () => {
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.click(foldedTab('SSH Tunnel'));
    fireEvent.click(screen.getByLabelText(/enable ssh tunnel/i));
  };

  it('selecting "SSH agent" hides key/password inputs, shows the security note, and saves auth {type: agent}', async () => {
    let savedProfile: any = null;
    renderWithProfiles([], (p) => { savedProfile = p; });

    await openSshTab();
    fireEvent.change(screen.getByPlaceholderText('ssh.server.com'), { target: { value: 'jump.example.com' } });
    fireEvent.change(screen.getByPlaceholderText('deploy'), { target: { value: 'ops' } });

    await pickSelectOption('ssh-auth-select', /ssh agent/i);

    // Key/password inputs are hidden; the security note is shown instead.
    expect(screen.queryByPlaceholderText('~/.ssh/id_ed25519')).not.toBeInTheDocument();
    expect(screen.queryByPlaceholderText('••••••••')).not.toBeInTheDocument();
    const note = screen.getByTestId('ssh-agent-note');
    expect(note).toHaveTextContent(/SSH_AUTH_SOCK/);
    expect(note).toHaveTextContent(/never/i);

    fireEvent.click(screen.getByRole('button', { name: /save/i }));
    await waitFor(() => {
      expect(savedProfile?.ssh).toEqual({
        enabled: true,
        host: 'jump.example.com',
        port: 22,
        user: 'ops',
        auth: { type: 'agent' },
      });
    });
  });

  it('switching back from agent to key/password restores those inputs', async () => {
    renderWithProfiles([]);
    await openSshTab();

    await pickSelectOption('ssh-auth-select', /ssh agent/i);
    expect(screen.getByTestId('ssh-agent-note')).toBeInTheDocument();

    await pickSelectOption('ssh-auth-select', /private key/i);
    expect(screen.queryByTestId('ssh-agent-note')).not.toBeInTheDocument();
    expect(screen.getByPlaceholderText('~/.ssh/id_ed25519')).toBeInTheDocument();
    expect(screen.getByPlaceholderText(/leave blank if the key is unencrypted/i)).toBeInTheDocument();

    await pickSelectOption('ssh-auth-select', /^password$/i);
    expect(screen.queryByTestId('ssh-agent-note')).not.toBeInTheDocument();
    expect(screen.getByPlaceholderText('••••••••')).toBeInTheDocument();
  });

  it('round-trips a saved profile with agent auth through edit and save', async () => {
    let savedProfile: any = null;
    renderWithProfiles([agentProfile], (p) => { savedProfile = p; });

    fireEvent.click((await screen.findAllByText('Bastion'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    // The SSH tab reflects the persisted agent auth without touching anything.
    fireEvent.click(foldedTab('SSH Tunnel'));
    expect(screen.getByTestId('ssh-agent-note')).toBeInTheDocument();
    expect(screen.queryByPlaceholderText('~/.ssh/id_ed25519')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /save/i }));
    await waitFor(() => {
      expect(savedProfile?.ssh).toEqual(agentProfile.ssh);
    });
  });

  it('displays a warning when SSH tunnel is enabled for a mongodb+srv:// connection (#440)', async () => {
    const srvProfile = {
      id: 'srv-1',
      name: 'Atlas Cluster',
      uri: 'mongodb+srv://user:pass@cluster0.abcde.mongodb.net/test',
      ssh: { enabled: true, host: 'jump.example.com', port: 22, user: 'ops', auth: { type: 'agent' } },
      color_tag: null,
    };
    renderWithProfiles([srvProfile]);

    fireEvent.click((await screen.findAllByText('Atlas Cluster'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    fireEvent.click(foldedTab('SSH Tunnel'));
    expect(screen.getByTestId('ssh-srv-warning')).toBeInTheDocument();
    expect(screen.getByTestId('ssh-srv-warning')).toHaveTextContent(/cannot be used with the current single-host SSH tunnel/i);
  });

  it('does not display srv warning for a standard mongodb:// connection', async () => {
    renderWithProfiles([agentProfile]);

    fireEvent.click((await screen.findAllByText('Bastion'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    fireEvent.click(foldedTab('SSH Tunnel'));
    expect(screen.queryByTestId('ssh-srv-warning')).not.toBeInTheDocument();
  });
});

describe('ConnectionManager Component', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  it('renders connection manager list when opened', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([
          { id: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' },
          { id: 'profile-2', name: 'Prod Cluster', uri: 'mongodb://localhost:27017' },
        ]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
      />
    );

    // Wait for profiles to render in the table/list tree
    await waitFor(() => {
      expect(screen.getAllByText('Mock DB 1')[0]).toBeInTheDocument();
      expect(screen.getAllByText('Prod Cluster')[0]).toBeInTheDocument();
    });

    expect(screen.getByRole('button', { name: /new\.\.\./i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^connect$/i })).toBeInTheDocument();
  });

  it('opens nested Connection Edit Dialog and allows saving new profile', async () => {
    let savedProfile: any = null;
    let profilesList = [
      { id: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' },
    ];

    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve(profilesList);
      }
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        profilesList.push(args.profile);
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
      />
    );

    // Click "New..."
    const newBtn = await screen.findByRole('button', { name: /new\.\.\./i });
    fireEvent.click(newBtn);
    fireEvent.click(await screen.findByTestId('enter-manually'));

    // Verify Connection Edit Dialog nested modal is visible
    expect(screen.getByText('New Connection')).toBeInTheDocument();

    const nameInput = screen.getByLabelText(/display name/i);
    await pickSelectOption('topology-select', /full uri string only/i);
    const uriInput = screen.getByLabelText(/connection uri/i);

    fireEvent.change(nameInput, { target: { value: 'Staging DB' } });
    fireEvent.change(uriInput, { target: { value: 'mongodb://staging:27017' } });

    // Click Save
    const saveBtn = screen.getByRole('button', { name: /save/i });
    fireEvent.click(saveBtn);

    // Verify it called save command and closed the edit dialog
    await waitFor(() => {
      expect(savedProfile).toEqual({
        id: expect.any(String),
        name: 'Staging DB',
        uri: 'mongodb://staging:27017',
        ssh: null,
        color_tag: null,
        mcp_enabled: false,
        connection_mode: 'normal',
        oidc: null,
      });
      // The nested modal should be closed
      expect(screen.queryByText('New Connection')).not.toBeInTheDocument();
      // The new profile should be added to the list
      expect(screen.getAllByText('Staging DB')[0]).toBeInTheDocument();
    });
  });

  it('creates a new folder from the connection manager toolbar', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
      />
    );

    fireEvent.click(await screen.findByRole('button', { name: /new folder/i }));

    const folderNameInput = screen.getByTestId('new-folder-name-input');
    fireEvent.change(folderNameInput, { target: { value: 'Production' } });
    fireEvent.click(screen.getByRole('button', { name: /create/i }));

    await waitFor(() => {
      expect(screen.getAllByText('Production').length).toBeGreaterThan(0);
    });

    fireEvent.click(screen.getByTestId('folder-filter-select'));
    expect(screen.getByRole('option', { name: 'Production' })).toBeInTheDocument();
    expect(screen.queryByTestId('new-folder-name-input')).not.toBeInTheDocument();

    const storedFolders = JSON.parse(localStorage.getItem('mqlens_folders') || '[]');
    expect(storedFolders).toEqual(expect.arrayContaining([
      expect.objectContaining({ name: 'Production', parentId: null, shared: false }),
    ]));
  });

  it('runs step-by-step validation checklist during connection test', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([]);
      }
      if (cmd === 'test_connection_uri') {
        expect(args.uri).toBe('mongodb://mock');
        // Simulate the backend streaming each real phase through the channel.
        const emit = (phase: string, status: string) => args.onPhase.onmessage({ phase, status });
        for (const p of ['parse', 'resolve', 'connect', 'ping']) {
          emit(p, 'start');
          emit(p, 'ok');
        }
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
      />
    );

    // Open edit dialog
    const newBtn = await screen.findByRole('button', { name: /new\.\.\./i });
    fireEvent.click(newBtn);
    fireEvent.click(await screen.findByTestId('enter-manually'));

    await pickSelectOption('topology-select', /full uri string only/i);
    const uriInput = screen.getByLabelText(/connection uri/i);
    fireEvent.change(uriInput, { target: { value: 'mongodb://mock' } });

    // Click Test Connection
    const testBtn = screen.getByRole('button', { name: /test connection/i });
    fireEvent.click(testBtn);

    // Verify validation steps appear and eventually succeed
    await waitFor(() => {
      expect(screen.getByText('Parse Connection URI')).toBeInTheDocument();
      expect(screen.getByText('Resolve Host & Port')).toBeInTheDocument();
      expect(screen.getByText('Initialize Driver Client')).toBeInTheDocument();
      expect(screen.getByText('Verify Connection (Ping)')).toBeInTheDocument();
    });

    // Steps painted from real phase updates; overall test reports success.
    await waitFor(() => {
      expect(screen.getByText('Connection test successful')).toBeInTheDocument();
    });
  });

  it('displays error message if test connection step fails', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([]);
      }
      if (cmd === 'test_connection_uri') {
        // Parse + resolve pass, then the connect phase fails.
        const emit = (phase: string, status: string, message?: string) =>
          args.onPhase.onmessage({ phase, status, message });
        emit('parse', 'start');
        emit('parse', 'ok');
        emit('resolve', 'start');
        emit('resolve', 'ok');
        emit('connect', 'start');
        emit('connect', 'fail', 'Connection timed out');
        return Promise.reject('Connection timed out');
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
      />
    );

    // Open edit dialog
    const newBtn = await screen.findByRole('button', { name: /new\.\.\./i });
    fireEvent.click(newBtn);
    fireEvent.click(await screen.findByTestId('enter-manually'));

    await pickSelectOption('topology-select', /full uri string only/i);
    const uriInput = screen.getByLabelText(/connection uri/i);
    fireEvent.change(uriInput, { target: { value: 'mongodb://invalid' } });

    // Click Test Connection
    const testBtn = screen.getByRole('button', { name: /test connection/i });
    fireEvent.click(testBtn);

    // Verify summarized error feedback is displayed (raw error lives behind "Show details").
    await waitFor(() => {
      expect(screen.getByTestId('test-result-summary')).toHaveTextContent(/timed out/i);
    }, { timeout: 4000 });
    fireEvent.click(screen.getByTestId('test-error-details-toggle'));
    expect(screen.getByTestId('test-error-detail')).toHaveTextContent('Connection timed out');

    // The result can be dismissed.
    fireEvent.click(screen.getByTestId('test-dismiss'));
    expect(screen.queryByTestId('test-result-summary')).toBeNull();
  });

  it('calls connect_db and triggers onConnect callback when Connect is clicked', async () => {
    const handleConnect = vi.fn();
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([
          { id: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' },
        ]);
      }
      if (cmd === 'connect_db') {
        expect(args.uri).toBe('mongodb://mock');
        return Promise.resolve('conn-abc-123');
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={handleConnect}
      />
    );

    // Wait for profile to load
    let profileNode: HTMLElement | null = null;
    await waitFor(() => {
      const nodes = screen.getAllByText('Mock DB 1');
      expect(nodes.length).toBeGreaterThan(0);
      profileNode = nodes[0];
    });
    if (profileNode) {
      fireEvent.click(profileNode);
    }

    // Click Connect button
    const connectBtn = screen.getByRole('button', { name: /^connect$/i });
    fireEvent.click(connectBtn);

    // Verify it called connect_db and passed connection ID to callback
    await waitFor(() => {
      expect(handleConnect).toHaveBeenCalledWith('conn-abc-123', 'Mock DB 1', 'mongodb://mock', 'profile-1', undefined, 'normal');
    });
  });

  it('displays green connection status dot for active connections', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([
          { id: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' },
          { id: 'profile-2', name: 'Prod DB', uri: 'mongodb://localhost:27017' },
        ]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const activeConnections = [
      { id: 'conn-1', profileId: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' }
    ];

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
        activeConnections={activeConnections}
      />
    );

    await waitFor(() => {
      expect(screen.getAllByText('Mock DB 1')[0]).toBeInTheDocument();
    });

    const connectedDot = screen.getByTitle('Connected');
    expect(connectedDot).toBeInTheDocument();
  });

  it('prevents connecting to duplicate connections', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([
          { id: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' },
        ]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const activeConnections = [
      { id: 'conn-1', profileId: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' }
    ];

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
        activeConnections={activeConnections}
      />
    );

    let profileNode: HTMLElement | null = null;
    await waitFor(() => {
      const nodes = screen.getAllByText('Mock DB 1');
      expect(nodes.length).toBeGreaterThan(0);
      profileNode = nodes[0];
    });
    if (profileNode) {
      fireEvent.click(profileNode);
    }

    const connectBtn = screen.getByRole('button', { name: /already connected/i });
    expect(connectBtn).toBeInTheDocument();
    expect(connectBtn).toBeDisabled();
  });

  it('saves a color tag from the preset palette', async () => {
    let savedProfile: any = null;
    let profilesList: any[] = [];

    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(profilesList);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        profilesList = [args.profile];
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
      />
    );

    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'Prod' } });
    await pickSelectOption('topology-select', /full uri string only/i);
    fireEvent.change(screen.getByLabelText(/connection uri/i), { target: { value: 'mongodb://prod' } });
    fireEvent.click(screen.getByRole('button', { name: /^color tag$/i }));
    fireEvent.click(screen.getByTestId('color-swatch-blue'));
    fireEvent.click(screen.getByRole('button', { name: /save/i }));

    await waitFor(() => {
      expect(savedProfile).toMatchObject({
        name: 'Prod',
        uri: 'mongodb://prod',
        color_tag: '#3b82f6',
      });
    });
  });

  it('saves a custom color from the color picker', async () => {
    let savedProfile: any = null;
    let profilesList: any[] = [];

    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(profilesList);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        profilesList = [args.profile];
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
      />
    );

    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'Custom' } });
    await pickSelectOption('topology-select', /full uri string only/i);
    fireEvent.change(screen.getByLabelText(/connection uri/i), { target: { value: 'mongodb://custom' } });
    fireEvent.click(screen.getByRole('button', { name: /^color tag$/i }));
    expect(screen.getByLabelText('Pick a custom color')).toBeInTheDocument();
    fireEvent.change(screen.getByTestId('color-picker-custom'), { target: { value: '#a1b2c3' } });
    fireEvent.click(screen.getByRole('button', { name: /save/i }));

    await waitFor(() => {
      expect(savedProfile).toMatchObject({
        name: 'Custom',
        uri: 'mongodb://custom',
        color_tag: '#a1b2c3',
      });
    });
  });

  it('shows color dots in the profile list for tagged connections', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([
          { id: 'p1', name: 'Staging', uri: 'mongodb://staging', color_tag: '#22c55e' },
          { id: 'p2', name: 'Prod', uri: 'mongodb://prod' },
        ]);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
      />
    );

    await waitFor(() => expect(screen.getAllByText('Staging')[0]).toBeInTheDocument());
    const dots = screen.getAllByTestId('connection-color-dot');
    expect(dots.length).toBeGreaterThanOrEqual(1);
    dots.forEach((dot) => {
      expect(dot).toHaveStyle({ backgroundColor: 'rgb(34, 197, 94)' });
    });
  });

  it('clears a saved color tag when none is selected', async () => {
    let savedProfile: any = null;
    const profilesList = [
      { id: 'p1', name: 'Staging', uri: 'mongodb://staging', color_tag: '#22c55e' },
    ];

    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(profilesList);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        profilesList[0] = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen={true}
        onClose={() => {}}
        onConnect={() => {}}
      />
    );

    await waitFor(() => expect(screen.getAllByText('Staging')[0]).toBeInTheDocument());
    fireEvent.click(screen.getAllByText('Staging')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.click(screen.getByRole('button', { name: /^color tag$/i }));
    fireEvent.click(screen.getByTestId('color-swatch-none'));
    fireEvent.click(screen.getByRole('button', { name: /save/i }));

    await waitFor(() => {
      expect(savedProfile).toMatchObject({
        id: 'p1',
        color_tag: null,
      });
    });
  });
});

describe('MCP opt-in flag (#98)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  it('saving with "Expose to MCP agents" checked round-trips mcp_enabled: true', async () => {
    let savedProfile: any = null;
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);

    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'Agent DB' } });
    await pickSelectOption('topology-select', /full uri string only/i);
    fireEvent.change(screen.getByLabelText(/connection uri/i), { target: { value: 'mongodb://agent' } });

    fireEvent.click(screen.getByLabelText(/expose to mcp agents/i));
    fireEvent.click(screen.getByRole('button', { name: /save/i }));

    await waitFor(() => {
      expect(savedProfile).toMatchObject({
        name: 'Agent DB',
        uri: 'mongodb://agent',
        mcp_enabled: true,
      });
    });
  });

  it('editing a profile without mcp_enabled renders the checkbox unchecked', async () => {
    const legacyProfile = { id: 'p-legacy', name: 'Legacy', uri: 'mongodb://legacy:27017' };
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([legacyProfile]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);

    await waitFor(() => expect(screen.getAllByText('Legacy')[0]).toBeInTheDocument());
    fireEvent.click(screen.getAllByText('Legacy')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    expect(screen.getByLabelText(/expose to mcp agents/i)).not.toBeChecked();
  });

  it('toggling the checkbox on and saving an old profile adds mcp_enabled: true', async () => {
    let savedProfile: any = null;
    const legacyProfile = { id: 'p-legacy', name: 'Legacy', uri: 'mongodb://legacy:27017' };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([legacyProfile]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);

    await waitFor(() => expect(screen.getAllByText('Legacy')[0]).toBeInTheDocument());
    fireEvent.click(screen.getAllByText('Legacy')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    const checkbox = screen.getByLabelText(/expose to mcp agents/i);
    expect(checkbox).not.toBeChecked();
    fireEvent.click(checkbox);
    fireEvent.click(screen.getByRole('button', { name: /save/i }));

    await waitFor(() => {
      expect(savedProfile).toMatchObject({
        id: 'p-legacy',
        mcp_enabled: true,
      });
    });
  });

  it('duplicating an MCP-exposed profile resets "Expose to MCP agents" to unchecked, while editing it keeps it checked (final fix wave)', async () => {
    const mcpProfile = { id: 'p-mcp', name: 'Agent DB', uri: 'mongodb://agent:27017', mcp_enabled: true };
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([mcpProfile]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);

    await waitFor(() => expect(screen.getAllByText('Agent DB')[0]).toBeInTheDocument());
    fireEvent.click(screen.getAllByText('Agent DB')[0]);

    // Edit path: unaffected, keeps mapping the original's flag.
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    expect(screen.getByLabelText(/expose to mcp agents/i)).toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: /^cancel$/i }));

    // Duplicate path: the new profile starts unexposed regardless.
    fireEvent.click(screen.getAllByText('Agent DB')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^duplicate$/i }));
    expect(screen.getByLabelText(/expose to mcp agents/i)).not.toBeChecked();
  });
});

describe('Connection mode segmented control (#188 Task 1)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  it('renders the three connection mode options, defaulting a new profile to Normal', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));

    expect(screen.getByTestId('connection-mode-normal')).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByTestId('connection-mode-read_only')).toHaveAttribute('aria-pressed', 'false');
    expect(screen.getByTestId('connection-mode-confirm_destructive')).toHaveAttribute('aria-pressed', 'false');
  });

  it('selecting a mode updates the segmented control selection', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));

    fireEvent.click(screen.getByTestId('connection-mode-read_only'));

    expect(screen.getByTestId('connection-mode-read_only')).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByTestId('connection-mode-normal')).toHaveAttribute('aria-pressed', 'false');
  });

  it('saving with "Confirm destructive" selected persists connection_mode', async () => {
    let savedProfile: any = null;
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'Prod' } });
    await pickSelectOption('topology-select', /full uri string only/i);
    fireEvent.change(screen.getByLabelText(/connection uri/i), { target: { value: 'mongodb://prod' } });

    fireEvent.click(screen.getByTestId('connection-mode-confirm_destructive'));
    fireEvent.click(screen.getByRole('button', { name: /save/i }));

    await waitFor(() => {
      expect(savedProfile).toMatchObject({
        name: 'Prod',
        uri: 'mongodb://prod',
        connection_mode: 'confirm_destructive',
      });
    });
  });

  it('editing a profile with a mode shows it selected in the segmented control', async () => {
    const roProfile = { id: 'p-ro', name: 'Read Only DB', uri: 'mongodb://ro:27017', connection_mode: 'read_only' };
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([roProfile]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await waitFor(() => expect(screen.getAllByText('Read Only DB')[0]).toBeInTheDocument());
    fireEvent.click(screen.getAllByText('Read Only DB')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    expect(screen.getByTestId('connection-mode-read_only')).toHaveAttribute('aria-pressed', 'true');
  });

  it('editing a legacy profile without connection_mode defaults the segmented control to Normal', async () => {
    const legacyProfile = { id: 'p-legacy', name: 'Legacy', uri: 'mongodb://legacy:27017' };
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([legacyProfile]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await waitFor(() => expect(screen.getAllByText('Legacy')[0]).toBeInTheDocument());
    fireEvent.click(screen.getAllByText('Legacy')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    expect(screen.getByTestId('connection-mode-normal')).toHaveAttribute('aria-pressed', 'true');
  });

  it('duplicating a read-only profile inherits its connection mode (opposite of mcpEnabled)', async () => {
    const roProfile = { id: 'p-ro', name: 'Prod', uri: 'mongodb://prod:27017', connection_mode: 'read_only' };
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([roProfile]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await waitFor(() => expect(screen.getAllByText('Prod')[0]).toBeInTheDocument());
    fireEvent.click(screen.getAllByText('Prod')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^duplicate$/i }));

    expect(screen.getByTestId('connection-mode-read_only')).toHaveAttribute('aria-pressed', 'true');
  });
});

describe('connecting before saving (#364)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  /** Open the editor on a blank connection and point it at `uri`. */
  const openEditorWith = async (uri: string) => {
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    await pickSelectOption('topology-select', /full uri string only/i);
    fireEvent.change(screen.getByLabelText(/connection uri/i), { target: { value: uri } });
  };

  it('opens the connection from the editor without writing a profile', async () => {
    const handleConnect = vi.fn();
    const calls: string[] = [];
    mockInvoke.mockImplementation((cmd, args) => {
      calls.push(cmd);
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') {
        expect(args.uri).toBe('mongodb://trial:27017');
        return Promise.resolve('conn-trial-1');
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    // The connection is live and the user is asked — not told — about saving.
    await screen.findByTestId('connect-save-offer');
    expect(calls).toContain('connect_db');
    expect(calls).not.toContain('save_connection_profile');
    // Nothing reaches the app until that question is answered, because
    // accepting a connection closes this manager.
    expect(handleConnect).not.toHaveBeenCalled();
  });

  it('declining the offer still opens the connection, under no profile', async () => {
    const handleConnect = vi.fn();
    const calls: string[] = [];
    mockInvoke.mockImplementation((cmd) => {
      calls.push(cmd);
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-trial-2');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    fireEvent.click(await screen.findByTestId('connect-skip-save-btn'));

    await waitFor(() => expect(handleConnect).toHaveBeenCalled());
    const [connId, , uri, profileId] = handleConnect.mock.calls[0];
    expect(connId).toBe('conn-trial-2');
    expect(uri).toBe('mongodb://trial:27017');
    // An id of its own, so a second trial connection is not mistaken for this
    // one by the app's dedupe-on-profileId.
    expect(profileId).toMatch(/^ephemeral:/);
    expect(calls).not.toContain('save_connection_profile');
  });

  it('accepting the offer saves it and opens it under the new profile', async () => {
    const handleConnect = vi.fn();
    let saved: any = null;
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(saved ? [saved] : []);
      if (cmd === 'connect_db') return Promise.resolve('conn-trial-3');
      if (cmd === 'save_connection_profile') {
        saved = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    fireEvent.click(await screen.findByTestId('connect-save-btn'));

    await waitFor(() => expect(handleConnect).toHaveBeenCalled());
    expect(saved).toMatchObject({ uri: 'mongodb://trial:27017' });
    // The live connection carries the identity it just acquired, not the
    // throwaway one — otherwise its tabs could never be reconnected to it.
    const [connId, , , profileId] = handleConnect.mock.calls[0];
    expect(connId).toBe('conn-trial-3');
    expect(profileId).toBe(saved.id);
    expect(profileId).not.toMatch(/^ephemeral:/);
  });

  it('keeps the editor open on failure, with the cause and the raw text', async () => {
    const handleConnect = vi.fn();
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.reject('Authentication failed.');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    // The diagnosis, not the driver's dump — and the editor is still there to
    // act on it, which is the whole point of not having saved first.
    await waitFor(() => {
      expect(screen.getByTestId('connect-error-summary')).toHaveTextContent(/authentication/i);
    });
    expect(screen.getByLabelText(/connection uri/i)).toBeInTheDocument();
    expect(handleConnect).not.toHaveBeenCalled();
    expect(screen.queryByTestId('connect-save-offer')).toBeNull();

    fireEvent.click(screen.getByTestId('connect-error-details-toggle'));
    expect(screen.getByTestId('connect-error-detail')).toHaveTextContent('Authentication failed.');
  });

  it('does not strand a live connection when the editor is dismissed', async () => {
    const handleConnect = vi.fn();
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-trial-4');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');

    // The offer replaces Cancel with an explicit choice, so Escape is the
    // way out that could actually strand the connection. It answers 'no
    // profile', not 'no connection': the connection is already open in the
    // backend, and abandoning it here would leak it.
    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => expect(handleConnect).toHaveBeenCalledWith(
      'conn-trial-4',
      expect.any(String),
      'mongodb://trial:27017',
      expect.stringMatching(/^ephemeral:/),
      undefined,
      'normal',
    ));
  });

  it('offers a name taken from the host rather than "New Connection"', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-trial-5');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb+srv://cluster0.ab12c.mongodb.net');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    await screen.findByTestId('connect-save-offer');
    expect(screen.getByLabelText(/display name/i)).toHaveValue('cluster0');
  });

  it('leaves a name the user typed alone', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-trial-6');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'Payments prod' } });
    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    await screen.findByTestId('connect-save-offer');
    expect(screen.getByLabelText(/display name/i)).toHaveValue('Payments prod');
  });

  it('connects an unchanged saved profile as itself, with nothing to save', async () => {
    const handleConnect = vi.fn();
    const calls: string[] = [];
    const profile = {
      id: 'profile-1',
      name: 'Mock DB 1',
      uri: 'mongodb://mock',
      ssh: null,
      color_tag: null,
      connection_mode: 'normal',
    };
    mockInvoke.mockImplementation((cmd) => {
      calls.push(cmd);
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'connect_db') return Promise.resolve('conn-existing');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    fireEvent.click((await screen.findAllByText('Mock DB 1'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.click(await screen.findByTestId('editor-connect-btn'));

    // Already saved, so it keeps its own identity and is not offered back to
    // the user as something new to file.
    await waitFor(() => expect(handleConnect).toHaveBeenCalledWith(
      'conn-existing',
      'Mock DB 1',
      'mongodb://mock',
      'profile-1',
      undefined,
      'normal',
    ));
    expect(screen.queryByTestId('connect-save-offer')).toBeNull();
    expect(calls).not.toContain('save_connection_profile');
  });
});

describe('the save offer cannot strand or misdescribe a connection (#369 review)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  const openEditorWith = async (uri: string) => {
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    await pickSelectOption('topology-select', /full uri string only/i);
    fireEvent.change(screen.getByLabelText(/connection uri/i), { target: { value: uri } });
  };

  it('adopts the connection when the editor is closed from its header button', async () => {
    const handleConnect = vi.fn();
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-header-close');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');

    // The header's X is a plain button, not a Radix close primitive, so it
    // never reaches the dialog's onOpenChange. Left to itself it would drop
    // the reference to a session still open in the backend.
    const closeButtons = screen.getAllByRole('button', { name: /^close$/i });
    fireEvent.click(closeButtons[closeButtons.length - 1]);

    await waitFor(() => expect(handleConnect).toHaveBeenCalled());
    expect(handleConnect.mock.calls[0][0]).toBe('conn-header-close');
  });

  it('takes the connection fields off screen once the offer is up', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-frozen');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://trial:27017');
    expect(screen.getByLabelText(/connection uri/i)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');

    // Answering the offer closes the dialog, so a field edited here could only
    // ever describe something other than the connection already open. The name
    // stays, because naming the thing is the question being asked.
    expect(screen.queryByLabelText(/connection uri/i)).toBeNull();
    expect(screen.queryByTestId('topology-select')).toBeNull();
    expect(screen.queryByRole('button', { name: /test connection/i })).toBeNull();
    expect(screen.getByLabelText(/display name/i)).toBeInTheDocument();
  });

  it('saves the configuration the connection was opened on', async () => {
    let saved: any = null;
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(saved ? [saved] : []);
      if (cmd === 'connect_db') return Promise.resolve('conn-tested');
      if (cmd === 'save_connection_profile') {
        saved = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://tested-host:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');
    fireEvent.click(screen.getByTestId('connect-save-btn'));

    // The profile and the live connection handed over beside it have to
    // describe the same server, or every later reconnect targets the wrong one.
    await waitFor(() => expect(saved).not.toBeNull());
    expect(saved.uri).toBe('mongodb://tested-host:27017');
  });

  it('refuses to connect a profile that is already active, edited or not', async () => {
    const handleConnect = vi.fn();
    const calls: string[] = [];
    const profile = {
      id: 'profile-1',
      name: 'Mock DB 1',
      uri: 'mongodb://mock',
      ssh: null,
      color_tag: null,
      connection_mode: 'normal',
    };
    mockInvoke.mockImplementation((cmd) => {
      calls.push(cmd);
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'connect_db') return Promise.resolve('conn-duplicate');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(
      <ConnectionManager
        isOpen
        onClose={() => {}}
        onConnect={handleConnect}
        activeConnections={[
          { id: 'live-1', profileId: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' },
        ]}
      />,
    );
    fireEvent.click((await screen.findAllByText('Mock DB 1'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    // Edited, so it is no longer "unchanged" — but saving still writes back
    // onto this same profile id, which the app already has a session for.
    fireEvent.change(await screen.findByLabelText(/display name/i), {
      target: { value: 'Mock DB 1 (tweaked)' },
    });
    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    await screen.findByTestId('editor-error');
    expect(screen.getByTestId('editor-error')).toHaveTextContent(/already active/i);
    expect(calls).not.toContain('connect_db');
    expect(handleConnect).not.toHaveBeenCalled();
  });

  it('hands the connection over once when Escape reaches both listeners', async () => {
    const handleConnect = vi.fn();
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-once');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');

    // One Escape, from inside the dialog where a real one comes from. It
    // bubbles to document, where Radix dismisses the layer, and on to window,
    // where useEscapeClose is listening — two handlers for one event, both
    // reading the same pendingSave because neither has re-rendered yet.
    fireEvent.keyDown(screen.getByTestId('connect-save-offer'), {
      key: 'Escape',
      bubbles: true,
    });

    await waitFor(() => expect(handleConnect).toHaveBeenCalled());
    // Twice would re-broadcast metadata, rebind tabs and refresh, all again.
    expect(handleConnect).toHaveBeenCalledTimes(1);
  });

  it('never hands over a nameless connection', async () => {
    const handleConnect = vi.fn();
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-nameless');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://someone:hunter2@named-host:27017/app');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');

    // Declining to save is not declining to be identifiable: an empty name
    // reaches the sidebar as a blank row. Clearing it here rather than before
    // Connect is what actually reaches the fallback — before Connect, the
    // offer's own prefill would fill it in and the fallback would never run.
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: '   ' } });
    fireEvent.click(screen.getByTestId('connect-skip-save-btn'));

    await waitFor(() => expect(handleConnect).toHaveBeenCalled());
    const name = handleConnect.mock.calls[0][1];
    expect(name).toBe('named-host');
    // And never the connection string. The name reaches pinned and favourite
    // state, which writes it to localStorage in clear text — CodeQL flagged
    // js/clear-text-storage-of-sensitive-data when this fell back to the URI.
    // Masking the password is not enough: `user@host` is still a credential
    // and an infrastructure detail. Only the host may be borrowed.
    expect(name).not.toContain('@');
    expect(name).not.toContain('someone');
    expect(name).not.toContain('hunter2');
  });

  it('does not let the editor be dismissed out from under a save', async () => {
    const handleConnect = vi.fn();
    let finishSave: (() => void) | null = null;
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-slow-save');
      if (cmd === 'save_connection_profile') {
        return new Promise<void>((resolve) => { finishSave = () => resolve(); });
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');
    fireEvent.click(screen.getByTestId('connect-save-btn'));
    await waitFor(() => expect(finishSave).not.toBeNull());

    // Escaping here would adopt under the throwaway id while the write is still
    // going, and the write would then hand the same session over again under
    // the saved profile's id — two identities for one connection.
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(handleConnect).not.toHaveBeenCalled();
    expect(screen.getByTestId('connect-save-offer')).toBeInTheDocument();

    finishSave!();
    await waitFor(() => expect(handleConnect).toHaveBeenCalledTimes(1));
    expect(handleConnect.mock.calls[0][3]).not.toMatch(/^ephemeral:/);
  });

  it('ignores edits made while the connection was still opening', async () => {
    const handleConnect = vi.fn();
    let saved: any = null;
    let settle: ((id: string) => void) | null = null;
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(saved ? [saved] : []);
      if (cmd === 'connect_db') {
        expect(args.uri).toBe('mongodb://tested-host:27017');
        return new Promise<string>((resolve) => { settle = resolve; });
      }
      if (cmd === 'save_connection_profile') {
        saved = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://tested-host:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await waitFor(() => expect(settle).not.toBeNull());

    // The fields only go off screen once the offer is up. Until then they are
    // live, and server selection can take half a minute.
    fireEvent.change(screen.getByLabelText(/connection uri/i), {
      target: { value: 'mongodb://typed-later:27017' },
    });
    settle!('conn-tested');
    await screen.findByTestId('connect-save-offer');

    // Everything the offer says has to describe what was connected to. A name
    // suggested from a host nobody connected to is the visible half of the
    // same mistake as saving one.
    expect(screen.getByLabelText(/display name/i)).toHaveValue('tested-host');

    fireEvent.click(screen.getByTestId('connect-save-btn'));
    await waitFor(() => expect(saved).not.toBeNull());
    expect(saved.uri).toBe('mongodb://tested-host:27017');
    await waitFor(() => expect(handleConnect).toHaveBeenCalled());
    expect(handleConnect.mock.calls[0][2]).toBe('mongodb://tested-host:27017');
  });

  it('adopts an unsaved connection under the host it actually reached', async () => {
    const handleConnect = vi.fn();
    let settle: ((id: string) => void) | null = null;
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return new Promise<string>((resolve) => { settle = resolve; });
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://tested-host:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await waitFor(() => expect(settle).not.toBeNull());
    fireEvent.change(screen.getByLabelText(/connection uri/i), {
      target: { value: 'mongodb://typed-later:27017' },
    });
    settle!('conn-adopted');
    await screen.findByTestId('connect-save-offer');

    // Clearing the name sends adoption to its fallback, which must derive from
    // the snapshot too — not from a form that has moved on.
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: '  ' } });
    fireEvent.click(screen.getByTestId('connect-skip-save-btn'));

    await waitFor(() => expect(handleConnect).toHaveBeenCalled());
    expect(handleConnect.mock.calls[0][1]).toBe('tested-host');
    expect(handleConnect.mock.calls[0][2]).toBe('mongodb://tested-host:27017');
  });

  it('carries the safeguard the connection was opened under, not a later one', async () => {
    const handleConnect = vi.fn();
    let settle: ((id: string) => void) | null = null;
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return new Promise<string>((resolve) => { settle = resolve; });
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://tested-host:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await waitFor(() => expect(settle).not.toBeNull());

    // The mode control is still reachable while the connection is opening.
    // Everything the offer hands over describes the attempt that was made, so
    // a mode chosen after it was dispatched belongs to a connection that was
    // never opened. (If read-only should instead win here on safety grounds,
    // that is a deliberate exception to the rule, not an accident of it.)
    fireEvent.click(screen.getByTestId('connection-mode-read_only'));
    settle!('conn-mode');
    await screen.findByTestId('connect-save-offer');
    fireEvent.click(screen.getByTestId('connect-skip-save-btn'));

    await waitFor(() => expect(handleConnect).toHaveBeenCalled());
    expect(handleConnect.mock.calls[0][5]).toBe('normal');
  });
  it('shows the URI it connected to, not the one left in the form', async () => {
    let settle: ((id: string) => void) | null = null;
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return new Promise<string>((resolve) => { settle = resolve; });
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://tested-host:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await waitFor(() => expect(settle).not.toBeNull());
    fireEvent.change(screen.getByLabelText(/connection uri/i), {
      target: { value: 'mongodb://typed-later:27017' },
    });
    settle!('conn-preview');
    await screen.findByTestId('connect-save-offer');

    // The URI preview and its Export button sit beside the name, above the
    // fields the offer hides — so they stay on screen under a banner that says
    // "Connected". Showing a host nobody connected to there, or exporting it as
    // the working configuration, is the visible half of saving the wrong one.
    const shown = screen.getByText(/^mongodb:\/\//);
    expect(shown).toHaveTextContent('tested-host');
    expect(shown).not.toHaveTextContent('typed-later');
  });

  it('does not answer the save offer when Escape was meant for the export dialog', async () => {
    const handleConnect = vi.fn();
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-export-escape');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');

    fireEvent.click(screen.getByTestId('editor-export-uri-btn'));
    await screen.findByTestId('export-uri-dialog');

    // The export dialog is its own Radix layer and dismisses itself. This
    // listener is on window, so the same keypress reached it too — and now that
    // the editor's Escape answers the save offer, it would have silently
    // chosen "Don't save" and closed the manager underneath.
    fireEvent.keyDown(window, { key: 'Escape' });

    expect(handleConnect).not.toHaveBeenCalled();
    expect(screen.getByTestId('connect-save-offer')).toBeInTheDocument();
  });

  it('gives every trial connection an identity of its own', async () => {
    const handleConnect = vi.fn();
    let n = 0;
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') {
        n += 1;
        return Promise.resolve(`conn-${n}`);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);

    for (const host of ['first-host', 'second-host']) {
      await openEditorWith(`mongodb://${host}:27017`);
      fireEvent.click(screen.getByTestId('editor-connect-btn'));
      await screen.findByTestId('connect-save-offer');
      fireEvent.click(screen.getByTestId('connect-skip-save-btn'));
      await waitFor(() => expect(handleConnect).toHaveBeenCalledTimes(host === 'first-host' ? 1 : 2));
    }

    // The app dedupes active connections on profileId, so two trial sessions
    // sharing one would mean the second silently never arrives. Uniqueness is
    // the whole job of this id — it is a namespace, not a secret.
    const [firstId, secondId] = handleConnect.mock.calls.map((c) => c[3]);
    expect(firstId).toMatch(/^ephemeral:/);
    expect(secondId).toMatch(/^ephemeral:/);
    expect(firstId).not.toBe(secondId);
  });

  it('does not let an abandoned attempt re-enable Connect for a live one', async () => {
    const handleConnect = vi.fn();
    const disconnected: string[] = [];
    const settlers: Array<(id: string) => void> = [];
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') {
        return new Promise<string>((resolve) => { settlers.push(resolve); });
      }
      if (cmd === 'disconnect_db') {
        disconnected.push(args.id);
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);

    // First attempt, then walk away from it while it is still going.
    await openEditorWith('mongodb://slow-one:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await waitFor(() => expect(settlers).toHaveLength(1));
    fireEvent.keyDown(window, { key: 'Escape' });

    // Second attempt, in a fresh editor, also still going.
    await openEditorWith('mongodb://slow-two:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await waitFor(() => expect(settlers).toHaveLength(2));
    expect(screen.getByTestId('editor-connect-btn')).toBeDisabled();

    // The abandoned one lands. It must release its own connection and nothing
    // else: clearing the button here would let a third click run two requests
    // under one generation, and the later to land would overwrite the earlier
    // pendingSave and strand its connection.
    settlers[0]('conn-abandoned');
    await waitFor(() => expect(disconnected).toEqual(['conn-abandoned']));
    expect(screen.getByTestId('editor-connect-btn')).toBeDisabled();
    expect(screen.queryByTestId('connect-save-offer')).toBeNull();

    // The live one still finishes normally.
    settlers[1]('conn-live');
    await screen.findByTestId('connect-save-offer');
  });

  // The backend holds the profile for a connect that names its stored URI, and
  // refuses one that is out of date (#371).
  describe('naming the saved server on connect (#371)', () => {
    const saved = { id: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock', ssh: null, color_tag: null, connection_mode: 'normal' };
    const setup = (connect: () => Promise<string> = () => Promise.resolve('conn-1')) => {
      const connects: any[] = [];
      const saves: any[] = [];
      let loads = 0;
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        if (cmd === 'load_connection_profiles') { loads += 1; return Promise.resolve([saved]); }
        if (cmd === 'connect_db') { connects.push(args); return connect(); }
        if (cmd === 'save_connection_profile') { saves.push(args); return Promise.resolve(); }
        return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
      });
      render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} activeConnections={[]} />);
      return { connects, saves, loads: () => loads };
    };

    it('does so from the profile list', async () => {
      const { connects } = setup();
      fireEvent.click((await screen.findAllByText('Mock DB 1'))[0]);
      fireEvent.click(screen.getByRole('button', { name: /^connect$/i }));
      await waitFor(() => expect(connects).toHaveLength(1));
      expect(connects[0]).toMatchObject({ profileId: 'profile-1', savedUri: 'mongodb://mock' });
    });

    it('does so from the editor only while the profile is untouched', async () => {
      const { connects } = setup();
      fireEvent.click((await screen.findAllByText('Mock DB 1'))[0]);
      fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
      await screen.findByLabelText(/display name/i);
      fireEvent.click(screen.getByTestId('editor-connect-btn'));
      await waitFor(() => expect(connects).toHaveLength(1));
      expect(connects[0].savedUri).toBe('mongodb://mock');
    });

    it('leaves it out for edited settings, whose save it would block', async () => {
      const { connects, saves } = setup();
      fireEvent.click((await screen.findAllByText('Mock DB 1'))[0]);
      fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
      fireEvent.change(await screen.findByLabelText(/display name/i), { target: { value: 'Edited' } });
      fireEvent.click(screen.getByTestId('editor-connect-btn'));
      await screen.findByTestId('connect-save-offer');
      expect(connects[0].savedUri).toBeNull();

      // The save is where that connection becomes the profile's.
      fireEvent.click(screen.getByTestId('connect-save-btn'));
      await waitFor(() => expect(saves).toHaveLength(1));
      expect(saves[0]).toMatchObject({ connectionId: 'conn-1', profile: { id: 'profile-1' } });
    });

    it('shows the current server in the untouched editor after a refused connect', async () => {
      const connects: any[] = [];
      let uri = 'mongodb://mock';
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        if (cmd === 'load_connection_profiles') return Promise.resolve([{ ...saved, uri }]);
        if (cmd === 'connect_db') {
          connects.push(args);
          uri = 'mongodb://moved';
          return Promise.reject('This connection was changed in another window.');
        }
        return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
      });
      render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} activeConnections={[]} />);
      fireEvent.click((await screen.findAllByText('Mock DB 1'))[0]);
      fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
      await screen.findByLabelText(/display name/i);
      fireEvent.click(screen.getByTestId('editor-connect-btn'));
      await waitFor(() => expect(screen.getByTestId('host-list')).toHaveValue('moved:27017'));
      await waitFor(() => expect(screen.getByTestId('editor-connect-btn')).toBeEnabled());
      fireEvent.click(screen.getByTestId('editor-connect-btn'));
      await waitFor(() => expect(connects).toHaveLength(2));
      expect(connects[1]).toMatchObject({ uri: 'mongodb://moved', savedUri: 'mongodb://moved' });
    });

    it('reloads the profiles after a refused connect, so the next one is current', async () => {
      const { loads } = setup(() => Promise.reject('This connection was changed in another window.'));
      fireEvent.click((await screen.findAllByText('Mock DB 1'))[0]);
      const before = loads();
      fireEvent.click(screen.getByRole('button', { name: /^connect$/i }));
      expect(await screen.findByText(/changed in another window/)).toBeInTheDocument();
      await waitFor(() => expect(loads()).toBe(before + 1));
    });
  });

  it('will not save onto a profile another window connected while the offer waited', async () => {
    const handleConnect = vi.fn();
    const calls: string[] = [];
    const profile = {
      id: 'profile-1',
      name: 'Mock DB 1',
      uri: 'mongodb://mock',
      ssh: null,
      color_tag: null,
      connection_mode: 'normal',
    };
    mockInvoke.mockImplementation((cmd) => {
      calls.push(cmd);
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'connect_db') return Promise.resolve('conn-ours');
      if (cmd === 'save_connection_profile') return Promise.resolve();
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const { rerender } = render(
      <ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} activeConnections={[]} />,
    );
    fireEvent.click((await screen.findAllByText('Mock DB 1'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    // Edited, so this is an offer rather than a plain reconnect.
    fireEvent.change(await screen.findByLabelText(/display name/i), {
      target: { value: 'Mock DB 1 (edited)' },
    });
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');

    // Another window connects the same profile while the offer sits there.
    // Nothing stopped it: this connection has not been announced yet.
    // Wrapped again: rerender replaces the whole tree, and this suite's render
    // helper is what supplies the DialogProvider.
    rerender(
      <DialogProvider>
        <ConnectionManager
          isOpen
          onClose={() => {}}
          onConnect={handleConnect}
          activeConnections={[
            { id: 'live-elsewhere', profileId: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' },
          ]}
        />
      </DialogProvider>,
    );

    calls.length = 0;
    fireEvent.click(screen.getByTestId('connect-save-btn'));

    // Saving would overwrite the profile and hand over a second live id that
    // App drops as a duplicate, leaving this session unreachable under a
    // profile that now describes a different server.
    expect(await screen.findByTestId('editor-error')).toHaveTextContent(/already active/i);
    expect(calls).not.toContain('save_connection_profile');
    expect(handleConnect).not.toHaveBeenCalled();
  });

  it('sees a profile claimed while the save was in flight, not just before it', async () => {
    const handleConnect = vi.fn();
    const disconnected: string[] = [];
    let finishSave: (() => void) | null = null;
    const profile = {
      id: 'profile-1',
      name: 'Mock DB 1',
      uri: 'mongodb://mock',
      ssh: null,
      color_tag: null,
      connection_mode: 'normal',
    };
    const taken = [
      { id: 'live-elsewhere', profileId: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' },
    ];
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'connect_db') return Promise.resolve('conn-ours');
      if (cmd === 'save_connection_profile') {
        return new Promise<void>((resolve) => { finishSave = () => resolve(); });
      }
      if (cmd === 'disconnect_db') {
        disconnected.push(args.id);
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const { rerender } = render(
      <ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} activeConnections={[]} />,
    );
    fireEvent.click((await screen.findAllByText('Mock DB 1'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.change(await screen.findByLabelText(/display name/i), {
      target: { value: 'Mock DB 1 (edited)' },
    });
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');

    // Save starts while the profile is free.
    fireEvent.click(screen.getByTestId('connect-save-btn'));
    await waitFor(() => expect(finishSave).not.toBeNull());

    // The other window claims it DURING the write. React re-renders with the
    // new prop, but the suspended handler still closes over the old array — so
    // a post-await check against the prop cannot see this at all.
    rerender(
      <DialogProvider>
        <ConnectionManager
          isOpen
          onClose={() => {}}
          onConnect={handleConnect}
          activeConnections={taken}
        />
      </DialogProvider>,
    );

    finishSave!();

    await waitFor(() => expect(disconnected).toEqual(['conn-ours']));
    expect(handleConnect).not.toHaveBeenCalled();
  });

  it('sees a profile claimed while an untouched reconnect was in flight', async () => {
    const handleConnect = vi.fn();
    const disconnected: string[] = [];
    let settle: ((id: string) => void) | null = null;
    const profile = {
      id: 'profile-1',
      name: 'Mock DB 1',
      uri: 'mongodb://mock',
      ssh: null,
      color_tag: null,
      connection_mode: 'normal',
    };
    const taken = [
      { id: 'live-elsewhere', profileId: 'profile-1', name: 'Mock DB 1', uri: 'mongodb://mock' },
    ];
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'connect_db') return new Promise<string>((resolve) => { settle = resolve; });
      if (cmd === 'disconnect_db') {
        disconnected.push(args.id);
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    const { rerender } = render(
      <ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} activeConnections={[]} />,
    );
    fireEvent.click((await screen.findAllByText('Mock DB 1'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    // Untouched, so this is a plain reconnect rather than an offer — the branch
    // that hands the connection straight over.
    fireEvent.click(await screen.findByTestId('editor-connect-btn'));
    await waitFor(() => expect(settle).not.toBeNull());

    rerender(
      <DialogProvider>
        <ConnectionManager
          isOpen
          onClose={() => {}}
          onConnect={handleConnect}
          activeConnections={taken}
        />
      </DialogProvider>,
    );

    settle!('conn-ours');

    // Handing it over would give App a row it drops as a duplicate while the
    // backend session stays open with nothing pointing at it.
    await waitFor(() => expect(disconnected).toEqual(['conn-ours']));
    expect(handleConnect).not.toHaveBeenCalled();
    expect(await screen.findByTestId('editor-error')).toHaveTextContent(/already active/i);
  });

  it('does not rename a saved profile that happens to be called New Connection', async () => {
    const handleConnect = vi.fn();
    let saved: any = null;
    const profile = {
      id: 'profile-1',
      name: 'New Connection',
      uri: 'mongodb://mock',
      ssh: null,
      color_tag: null,
      connection_mode: 'normal',
    };
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'connect_db') return Promise.resolve('conn-named');
      if (cmd === 'save_connection_profile') {
        saved = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    fireEvent.click((await screen.findAllByText('New Connection'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));

    // Touch a connection setting, never the name — that is what routes this
    // through the offer rather than a plain reconnect.
    fireEvent.click(await screen.findByTestId('connection-mode-read_only'));
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');

    // "New Connection" is a placeholder only where the app puts it. Here it is
    // a name somebody chose, and matching it by string alone renamed their
    // profile on save without them touching the field.
    expect(screen.getByLabelText(/display name/i)).toHaveValue('New Connection');

    fireEvent.click(screen.getByTestId('connect-save-btn'));
    await waitFor(() => expect(saved).not.toBeNull());
    expect(saved.name).toBe('New Connection');
  });

  it('releases a connection that arrives after the editor was dismissed', async () => {
    const handleConnect = vi.fn();
    const disconnected: string[] = [];
    let settle: ((id: string) => void) | null = null;
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return new Promise<string>((resolve) => { settle = resolve; });
      if (cmd === 'disconnect_db') {
        disconnected.push(args.id);
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://slow-host:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    // Server selection can take half a minute, and the user is entitled to
    // walk away from it. Nothing is pending yet, so the editor just closes.
    await waitFor(() => expect(settle).not.toBeNull());
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('connect-save-offer')).toBeNull();

    // The answer arrives with nobody waiting for it. Held as `pendingSave` it
    // would be an invisible handle the next editor silently discards, leaving
    // the session open and unreachable — so it has to be given back.
    settle!('conn-abandoned');
    await waitFor(() => expect(disconnected).toEqual(['conn-abandoned']));
    expect(handleConnect).not.toHaveBeenCalled();
    expect(screen.queryByTestId('connect-save-offer')).toBeNull();
  });

  it('still offers a connection that arrives while the editor is open', async () => {
    const handleConnect = vi.fn();
    const disconnected: string[] = [];
    let settle: ((id: string) => void) | null = null;
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return new Promise<string>((resolve) => { settle = resolve; });
      if (cmd === 'disconnect_db') {
        disconnected.push(args.id);
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={handleConnect} />);
    await openEditorWith('mongodb://slow-host:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    // The generation guard must not fire for the ordinary slow connection.
    await waitFor(() => expect(settle).not.toBeNull());
    settle!('conn-patient');
    await screen.findByTestId('connect-save-offer');
    expect(disconnected).toEqual([]);
  });

  it('says why Save did nothing when the name has been cleared', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-unnamed');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://trial:27017');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await screen.findByTestId('connect-save-offer');

    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: '  ' } });
    fireEvent.click(screen.getByTestId('connect-save-btn'));

    // Without an outlet inside the dialog this reason rendered behind the
    // modal, and Save just appeared to do nothing.
    expect(await screen.findByTestId('editor-error')).toHaveTextContent(/display name/i);
    expect(screen.getByTestId('connect-save-offer')).toBeInTheDocument();
  });
});

describe('suggestConnectionName', () => {
  const withHost = (host: string, port = '27017') =>
    ({ ...baseConn, topology: 'standalone', hosts: [{ host, port }], name: 'New Connection' }) as any;

  it('names an Atlas cluster after the cluster, not the whole SRV record', () => {
    expect(suggestConnectionName(withHost('cluster0.ab12c.mongodb.net'))).toBe('cluster0');
  });

  it('keeps an ordinary hostname whole', () => {
    expect(suggestConnectionName(withHost('db.internal.example.com'))).toBe('db.internal.example.com');
  });

  it('reads the host out of a URI-only connection', () => {
    expect(
      suggestConnectionName({
        ...baseConn,
        topology: 'uri',
        uri: 'mongodb://user:pw@shard.example.com:27017/app',
        name: 'New Connection',
      } as any),
    ).toBe('shard.example.com');
  });

  it('falls back to the existing name when there is no host to go on', () => {
    expect(suggestConnectionName({ ...baseConn, topology: 'standalone', hosts: [], name: 'Untitled' } as any)).toBe(
      'Untitled',
    );
  });
});

describe('URI import and export', () => {
  const prodProfile = {
    id: 'p1',
    name: 'Prod',
    uri: 'mongodb://alice:pw@db1:27017/sales?tls=true&proxyHost=p&proxyPassword=ppw',
    ssh: { enabled: true, host: 'jump', port: 22, user: 'ops', auth: { type: 'password', password: 'sp' } },
    color_tag: null,
  };
  const redacted = 'mongodb://alice@db1:27017/sales?tls=true&proxyHost=p';

  const setupClipboard = () => {
    const readText = vi.fn();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { readText, writeText },
      configurable: true,
    });
    return { readText, writeText };
  };

  const renderManager = (profiles: any[] = []) => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(profiles);
      return Promise.resolve([]);
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
  };

  const openImportMenu = async () => {
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.pointerDown(screen.getByTestId('import-uri-btn'), { button: 0, ctrlKey: false });
  };

  beforeEach(() => {
    mockOpenDialog.mockReset();
    mockSaveDialog.mockReset();
    mockReadTextFile.mockReset();
    mockWriteTextFile.mockReset();
    localStorage.clear();
  });

  it('imports a URI from the clipboard into the editor form', async () => {
    const { readText } = setupClipboard();
    readText.mockResolvedValue('MONGO_URL="mongodb://u:p@db.imported.example:27017/app"');
    renderManager();

    await openImportMenu();
    fireEvent.click(await screen.findByTestId('import-from-clipboard'));

    await waitFor(() => {
      expect(screen.getByTestId('host-list')).toHaveValue('db.imported.example:27017');
    });
  });

  it('shows an inline error when the clipboard has no mongodb URI', async () => {
    const { readText } = setupClipboard();
    readText.mockResolvedValue('postgres://u:p@host/db');
    renderManager();

    await openImportMenu();
    fireEvent.click(await screen.findByTestId('import-from-clipboard'));

    expect(await screen.findByTestId('import-uri-error')).toHaveTextContent(/no mongodb/i);
  });

  it('imports the first URI found in a picked file', async () => {
    setupClipboard();
    mockOpenDialog.mockResolvedValue('/tmp/creds.env');
    mockReadTextFile.mockResolvedValue('A=1\nURL=mongodb+srv://u@cluster.file.example/app\n');
    renderManager();

    await openImportMenu();
    fireEvent.click(await screen.findByTestId('import-from-file'));

    await waitFor(() => {
      expect(screen.getByTestId('host-list')).toHaveValue('cluster.file.example');
    });
  });

  it('exports a redacted URI by default, notes the SSH tunnel, and includes the password on demand', async () => {
    const { writeText } = setupClipboard();
    renderManager([prodProfile]);

    fireEvent.click((await screen.findAllByText('Prod'))[0]);
    fireEvent.click(screen.getByTestId('export-uri-btn'));

    const preview = await screen.findByTestId('export-uri-preview');
    expect(preview).toHaveTextContent(redacted);
    expect(preview).not.toHaveTextContent('pw');
    expect(screen.getByTestId('export-ssh-note')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('export-copy-btn'));
    expect(writeText).toHaveBeenCalledWith(redacted);

    fireEvent.click(screen.getByTestId('export-include-password'));
    await waitFor(() => expect(preview).toHaveTextContent('alice:pw@'));

    fireEvent.click(screen.getByTestId('export-copy-btn'));
    expect(writeText).toHaveBeenLastCalledWith(prodProfile.uri);
  });

  it('drops the query string when connection settings are excluded', async () => {
    setupClipboard();
    renderManager([prodProfile]);

    fireEvent.click((await screen.findAllByText('Prod'))[0]);
    fireEvent.click(screen.getByTestId('export-uri-btn'));

    const preview = await screen.findByTestId('export-uri-preview');
    fireEvent.click(screen.getByTestId('export-include-settings'));
    await waitFor(() => expect(preview).toHaveTextContent(/^mongodb:\/\/alice@db1:27017\/sales$/));
  });

  it('saves the export to a file via the save dialog', async () => {
    setupClipboard();
    mockSaveDialog.mockResolvedValue('/tmp/conn.txt');
    mockWriteTextFile.mockResolvedValue(undefined);
    renderManager([prodProfile]);

    fireEvent.click((await screen.findAllByText('Prod'))[0]);
    fireEvent.click(screen.getByTestId('export-uri-btn'));
    await screen.findByTestId('export-uri-preview');
    fireEvent.click(screen.getByTestId('export-save-btn'));

    await waitFor(() => {
      expect(mockWriteTextFile).toHaveBeenCalledWith('/tmp/conn.txt', `${redacted}\n`);
    });
  });

  it('exports all saved profile URIs to clipboard as JSON without passwords by default', async () => {
    const { writeText } = setupClipboard();
    renderManager([
      { id: 'p1', name: 'Local', uri: 'mongodb://user:secret@localhost:27017/local', ssh: null, color_tag: null },
      { id: 'p2', name: 'Prod', uri: 'mongodb://admin:pw@prod.example.com:27017/prod?replicaSet=rs0', ssh: null, color_tag: null },
    ]);

    fireEvent.click((await screen.findAllByText('Local'))[0]);
    fireEvent.click(screen.getByTestId('export-all-uris-btn'));
    await screen.findByTestId('export-uri-preview');
    fireEvent.click(screen.getByTestId('export-copy-btn'));

    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith(
        JSON.stringify(
          {
            folders: [
              { name: 'Local resources', connections: [] },
            ],
            connections: [
              { name: 'Local', uri: 'mongodb://user@localhost:27017/local' },
              { name: 'Prod', uri: 'mongodb://admin@prod.example.com:27017/prod?replicaSet=rs0' },
            ],
          },
          null,
          2,
        ),
      );
    });
  });

  it('imports multiple connections from MQLens JSON including folders', async () => {
    const saved: Array<{ name: string; uri: string }> = [];
    mockInvoke.mockImplementation((cmd: string, args?: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        saved.push({ name: args.profile.name, uri: args.profile.uri });
        return Promise.resolve();
      }
      return Promise.resolve([]);
    });
    setupClipboard();
    mockOpenDialog.mockResolvedValue('/tmp/connections.json');
    mockReadTextFile.mockResolvedValue(JSON.stringify({
      folders: [
        {
          name: 'Team',
          connections: [
            { name: 'Atlas', uri: 'mongodb+srv://user:pw@cluster0.example.net/app' },
          ],
        },
      ],
      connections: [
        { name: 'Local', uri: 'mongodb://localhost:27017' },
      ],
    }));

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);

    await openImportMenu();
    fireEvent.click(await screen.findByTestId('import-from-file'));
    fireEvent.click(await screen.findByRole('button', { name: /import all/i }));

    await waitFor(() => {
      expect(saved).toEqual([
        { name: 'Atlas', uri: 'mongodb+srv://user:pw@cluster0.example.net/app' },
        { name: 'Local', uri: 'mongodb://localhost:27017' },
      ]);
    });

    const storedFolders = JSON.parse(localStorage.getItem('mqlens_folders') || '[]') as Array<{ name: string }>;
    expect(storedFolders.some((folder) => folder.name === 'Team')).toBe(true);
    const profileMap = JSON.parse(localStorage.getItem('mqlens_profile_folders') || '{}') as Record<string, string>;
    expect(Object.keys(profileMap).length).toBeGreaterThanOrEqual(1);
  });

  it('keeps the SSH tunnel an MQLens export carried', async () => {
    const saved: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args?: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        saved.push(args.profile);
        return Promise.resolve();
      }
      return Promise.resolve([]);
    });
    setupClipboard();
    mockOpenDialog.mockResolvedValue('/tmp/connections.json');
    const ssh = { host: 'bastion.example', port: 2222, user: 'ops', auth: { type: 'agent' } };
    mockReadTextFile.mockResolvedValue(JSON.stringify({
      connections: [{ name: 'Tunnelled', uri: 'mongodb://10.0.0.5:27017', ssh }, { name: 'Direct', uri: 'mongodb://localhost:27017' }],
    }));

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await openImportMenu();
    fireEvent.click(await screen.findByTestId('import-from-file'));
    fireEvent.click(await screen.findByRole('button', { name: /import all/i }));

    await waitFor(() => expect(saved).toHaveLength(2));
    expect(saved[0].ssh).toEqual({ enabled: true, ...ssh });
    expect(saved[1].ssh).toBeNull();
  });

  it('keeps the SSH tunnel of a single exported connection, which opens in the editor', async () => {
    let savedProfile: any = null;
    mockInvoke.mockImplementation((cmd: string, args?: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.resolve([]);
    });
    setupClipboard();
    mockOpenDialog.mockResolvedValue('/tmp/connections.json');
    const ssh = { host: 'bastion.example', port: 2222, user: 'ops', auth: { type: 'key', path: '/keys/ops' } };
    mockReadTextFile.mockResolvedValue(JSON.stringify({ connections: [{ name: 'Tunnelled', uri: 'mongodb://10.0.0.5:27017', ssh }] }));

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await openImportMenu();
    fireEvent.click(await screen.findByTestId('import-from-file'));

    await waitFor(() => expect(screen.getByLabelText(/display name/i)).toHaveValue('Tunnelled'));
    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));
    await waitFor(() => expect(savedProfile).not.toBeNull());
    expect(savedProfile.ssh).toMatchObject({ enabled: true, host: 'bastion.example', port: 2222, user: 'ops', auth: { type: 'key', path: '/keys/ops' } });
  });

  it('imports multiple URIs from a Studio 3T-style export file', async () => {
    const saved: Array<{ name: string; uri: string }> = [];
    mockInvoke.mockImplementation((cmd: string, args?: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        saved.push({ name: args.profile.name, uri: args.profile.uri });
        return Promise.resolve();
      }
      return Promise.resolve([]);
    });
    setupClipboard();
    mockOpenDialog.mockResolvedValue('/tmp/studio3t.uri');
    mockReadTextFile.mockResolvedValue([
      '# Local',
      'mongodb://localhost:27017',
      '',
      '# Production',
      'mongodb://user:pw@prod.example.com:27017/app',
    ].join('\n'));

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);

    await openImportMenu();
    fireEvent.click(await screen.findByTestId('import-from-file'));
    fireEvent.click(await screen.findByRole('button', { name: /import all/i }));

    await waitFor(() => {
      expect(saved).toEqual([
        { name: 'Local', uri: 'mongodb://localhost:27017' },
        { name: 'Production', uri: 'mongodb://user:pw@prod.example.com:27017/app' },
      ]);
      expect(screen.queryByTestId('import-uri-success')).not.toBeInTheDocument();
    });
  });
});

describe('OIDC auth method and URI round-trip (#430)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  const openAuthTab = async () => {
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.click(screen.getByRole('button', { name: /^authentication$/i }));
  };

  it('builds an OIDC URI with the mechanism and $external, and drops a stale password', () => {
    const uri = buildUri({ ...baseConn, authMethod: 'oidc', authPass: 'leftover-pw' });
    expect(uri).toContain('authMechanism=MONGODB-OIDC');
    expect(uri).toContain('authSource=$external');
    expect(uri).not.toContain('authMechanismProperties');
    expect(uri).not.toContain('leftover-pw');
  });

  it('never writes ALLOWED_HOSTS into the URI, because the driver rejects it', () => {
    const uri = buildUri({
      ...baseConn,
      authMethod: 'oidc',
      oidcAllowedHosts: 'mongo.corp.example.com',
    });
    expect(uri).not.toContain('ALLOWED_HOSTS');
    expect(uri).not.toContain('mongo.corp.example.com');
  });

  it('restores the auth method from an imported OIDC URI (allowed hosts are never in the URI)', () => {
    const state = parseUriIntoFields(
      'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external',
    );
    expect(state.authMethod).toBe('oidc');
    expect(state.authDb).toBe('admin');
  });

  it('round-trips an OIDC URI without drift', () => {
    const uri = 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external';
    const rebuilt = buildUri({ ...baseConn, ...parseUriIntoFields(uri) });
    expect(rebuilt).toContain('authMechanism=MONGODB-OIDC');
    expect(rebuilt).toContain('authSource=$external');
  });

  it('keeps no token material in a redacted OIDC URI', () => {
    const uri = 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external';
    expect(stripUriSecrets(uri)).toBe(uri);
  });

  describe('buildOidcConfig', () => {
    it('splits the allowed-hosts text on commas, trims, and drops empties', () => {
      expect(
        buildOidcConfig({ ...baseConn, authMethod: 'oidc', oidcAllowedHosts: ' a.example.com ,, b.example.com ,' }),
      ).toEqual({ allowed_hosts: ['a.example.com', 'b.example.com'] });
    });

    it('returns null when the method is not oidc, even with hosts typed in', () => {
      expect(
        buildOidcConfig({ ...baseConn, authMethod: 'scram-256', oidcAllowedHosts: 'a.example.com' }),
      ).toBeNull();
    });

    it('returns null when oidc is selected but the host list is empty', () => {
      expect(buildOidcConfig({ ...baseConn, authMethod: 'oidc', oidcAllowedHosts: '  , ,' })).toBeNull();
    });

    // T21: the ID-token option is a setting of its own, so a profile with
    // only it set still has an OIDC config to send and save.
    it('returns just use_id_token when that is the only OIDC setting', () => {
      expect(
        buildOidcConfig({ ...baseConn, authMethod: 'oidc', oidcAllowedHosts: '', oidcUseIdToken: true }),
      ).toEqual({ use_id_token: true });
    });

    it('carries the allowed hosts and use_id_token together', () => {
      expect(
        buildOidcConfig({ ...baseConn, authMethod: 'oidc', oidcAllowedHosts: 'a.example.com', oidcUseIdToken: true }),
      ).toEqual({ allowed_hosts: ['a.example.com'], use_id_token: true });
    });

    it('leaves use_id_token out when it is off', () => {
      expect(
        buildOidcConfig({ ...baseConn, authMethod: 'oidc', oidcAllowedHosts: 'a.example.com', oidcUseIdToken: false }),
      ).toEqual({ allowed_hosts: ['a.example.com'] });
    });

    it('returns null when the method is not oidc, even with use_id_token set', () => {
      expect(
        buildOidcConfig({ ...baseConn, authMethod: 'scram-256', oidcAllowedHosts: '', oidcUseIdToken: true }),
      ).toBeNull();
    });
  });

  it('offers OIDC in the auth selector', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await openAuthTab();
    fireEvent.click(screen.getByTestId('auth-method-select'));
    expect(await screen.findByRole('option', { name: /oidc \(browser login\)/i })).toBeInTheDocument();
  });

  it('hides password and auth-database fields for OIDC and explains the browser login', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await openAuthTab();
    await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);

    expect(screen.queryByLabelText(/^password$/i)).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/authentication database/i)).not.toBeInTheDocument();
    expect(screen.getByText(/opens in your system browser/i)).toBeInTheDocument();
  });

  it('splits the allowed-hosts field on commas, trims, and drops empties on save', async () => {
    let savedProfile: any = null;
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await openAuthTab();
    await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);

    fireEvent.change(screen.getByLabelText(/allowed hosts/i), {
      target: { value: ' mongo.corp.example.com ,, other.example.com ,' },
    });
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'Self-managed OIDC' } });

    fireEvent.click(screen.getByRole('button', { name: /save/i }));
    await waitFor(() => {
      expect(savedProfile?.oidc).toEqual({
        allowed_hosts: ['mongo.corp.example.com', 'other.example.com'],
      });
    });
  });

  it('sends oidc:null on save when the auth method is not oidc', async () => {
    let savedProfile: any = null;
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'Plain' } });
    fireEvent.click(screen.getByRole('button', { name: /save/i }));
    await waitFor(() => {
      expect(savedProfile?.oidc).toBeNull();
    });
  });

  it('sends oidc:null on save when oidc is selected but the allowed-hosts list is empty', async () => {
    let savedProfile: any = null;
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await openAuthTab();
    await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'Atlas OIDC' } });
    fireEvent.click(screen.getByRole('button', { name: /save/i }));
    await waitFor(() => {
      expect(savedProfile?.oidc).toBeNull();
    });
  });

  it('restores allowed hosts from the saved profile on reopen, not from the URI', async () => {
    const profile = {
      id: 'p-oidc',
      name: 'Corp OIDC',
      uri: 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external',
      ssh: null,
      color_tag: null,
      oidc: { allowed_hosts: ['mongo.corp.example.com', 'backup.corp.example.com'] },
    };
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click((await screen.findAllByText('Corp OIDC'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.click(screen.getByRole('button', { name: /^authentication$/i }));
    expect(screen.getByLabelText(/allowed hosts/i)).toHaveValue('mongo.corp.example.com, backup.corp.example.com');
  });

  it('preserves OIDC settings when duplicating a saved profile', async () => {
    let savedProfile: any = null;
    const profile = {
      id: 'p-oidc',
      name: 'Corp OIDC',
      uri: 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external',
      ssh: null,
      color_tag: null,
      oidc: {
        allowed_hosts: ['mongo.corp.example.com', 'backup.corp.example.com'],
        use_id_token: true,
      },
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await waitFor(() => expect(screen.getAllByText('Corp OIDC')[0]).toBeInTheDocument());
    fireEvent.click(screen.getAllByText('Corp OIDC')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^duplicate$/i }));
    fireEvent.click(screen.getByRole('button', { name: /^authentication$/i }));

    expect(screen.getByLabelText(/allowed hosts/i)).toHaveValue('mongo.corp.example.com, backup.corp.example.com');
    expect(screen.getByRole('checkbox', { name: /use id token instead of access token/i })).toBeChecked();

    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));

    await waitFor(() => {
      expect(savedProfile?.uri).toContain('authMechanism=MONGODB-OIDC');
      expect(savedProfile?.oidc).toEqual(profile.oidc);
    });
  });

  it('sends the OIDC config built from the editor when connecting an unsaved configuration', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.resolve('conn-oidc-1');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openAuthTab();
    await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);
    fireEvent.change(screen.getByLabelText(/allowed hosts/i), {
      target: { value: 'mongo.corp.example.com' },
    });

    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    await waitFor(() => {
      const call = calls.find((c) => c.cmd === 'connect_db');
      expect(call?.args?.oidc).toEqual({ allowed_hosts: ['mongo.corp.example.com'] });
    });
  });

  describe('"Use ID token instead of access token" (T21)', () => {
    const useIdToken = () => screen.getByRole('checkbox', { name: /use id token instead of access token/i });

    it('offers the option, off by default, with help text that names the audience', async () => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'load_connection_profiles') return Promise.resolve([]);
        return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
      });
      render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
      await openAuthTab();
      await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);

      expect(useIdToken()).not.toBeChecked();
      expect(screen.getByText(/rejects your identity provider's access tokens/i)).toHaveTextContent(/client id/i);
    });

    it('is not offered for other authentication methods', async () => {
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'load_connection_profiles') return Promise.resolve([]);
        return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
      });
      render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
      await openAuthTab();

      expect(screen.queryByRole('checkbox', { name: /use id token/i })).not.toBeInTheDocument();
    });

    it('saves use_id_token on its own, with no allowed hosts', async () => {
      let savedProfile: any = null;
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        if (cmd === 'load_connection_profiles') return Promise.resolve([]);
        if (cmd === 'save_connection_profile') {
          savedProfile = args.profile;
          return Promise.resolve();
        }
        return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
      });
      render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
      await openAuthTab();
      await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);
      fireEvent.click(useIdToken());
      fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'cidaas' } });

      fireEvent.click(screen.getByRole('button', { name: /save/i }));

      await waitFor(() => {
        expect(savedProfile?.oidc).toEqual({ use_id_token: true });
      });
    });

    it('is restored from the saved profile on reopen', async () => {
      const profile = {
        id: 'p-cidaas',
        name: 'cidaas OIDC',
        uri: 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external',
        ssh: null,
        color_tag: null,
        oidc: { use_id_token: true },
      };
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
        return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
      });
      render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
      fireEvent.click((await screen.findAllByText('cidaas OIDC'))[0]);
      fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
      fireEvent.click(screen.getByRole('button', { name: /^authentication$/i }));

      expect(useIdToken()).toBeChecked();
    });

    it('sends use_id_token to connect_db for an unsaved configuration', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') return Promise.resolve([]);
        if (cmd === 'connect_db') return Promise.resolve('conn-oidc-1');
        return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
      });
      render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
      await openAuthTab();
      await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);
      fireEvent.click(useIdToken());

      fireEvent.click(screen.getByTestId('editor-connect-btn'));

      await waitFor(() => {
        const call = calls.find((c) => c.cmd === 'connect_db');
        expect(call?.args?.oidc).toEqual({ use_id_token: true });
      });
    });

    it('sends use_id_token to test_connection_uri', async () => {
      const calls: any[] = [];
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') return Promise.resolve([]);
        if (cmd === 'test_connection_uri') return Promise.resolve();
        return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
      });
      render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
      await openAuthTab();
      await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);
      fireEvent.click(useIdToken());

      fireEvent.click(screen.getByRole('button', { name: /test connection/i }));

      await waitFor(() => {
        const call = calls.find((c) => c.cmd === 'test_connection_uri');
        expect(call?.args?.oidc).toEqual({ use_id_token: true });
      });
    });

    it('sends a saved profile’s use_id_token to connect_db from the profile list', async () => {
      const calls: any[] = [];
      const profile = {
        id: 'p-cidaas',
        name: 'cidaas OIDC',
        uri: 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external',
        ssh: null,
        color_tag: null,
        oidc: { use_id_token: true },
      };
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        calls.push({ cmd, args });
        if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
        if (cmd === 'connect_db') return Promise.resolve('conn-cidaas');
        return Promise.resolve(null);
      });
      render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
      fireEvent.click((await screen.findAllByText('cidaas OIDC'))[0]);
      fireEvent.click(screen.getByRole('button', { name: /^connect$/i }));

      await waitFor(() => {
        const call = calls.find((c) => c.cmd === 'connect_db');
        expect(call?.args?.oidc).toEqual({ use_id_token: true });
      });
    });
  });

  it('sends the OIDC config built from the editor to test_connection_uri', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'test_connection_uri') return Promise.resolve();
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openAuthTab();
    await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);
    fireEvent.change(screen.getByLabelText(/allowed hosts/i), {
      target: { value: 'mongo.corp.example.com' },
    });

    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));

    await waitFor(() => {
      const call = calls.find((c) => c.cmd === 'test_connection_uri');
      expect(call?.args?.oidc).toEqual({ allowed_hosts: ['mongo.corp.example.com'] });
    });
  });
});

// A `loginId` is minted only when this says yes, and the backend starts a
// browser login whenever the driver reads the URI as MONGODB-OIDC. So this must
// read a URI the way `uri_requests_oidc` (oidc_login.rs) does, or a login runs
// with no Cancel. The cases mirror that function's own tests.
describe('isOidcUri reads the mechanism as the backend does (#430)', () => {
  it.each([
    'mongodb://h:27017/?authMechanism=MONGODB-OIDC&authSource=$external',
    'mongodb://h/?authSource=%24external&authmechanism=MONGODB-OIDC',
    'mongodb://h/?AUTHMECHANISM=mongodb-oidc',
    'mongodb://h/db?authMechanism=MONGODB%2DOIDC',
    'mongodb://h/?authmechanism=MONGODB%2DOIDC&authSource=%24external',
    'mongodb+srv://cluster.example.com/?retryWrites=true;authMechanism=MONGODB-OIDC',
    'mongodb://h/?authMechanism= MONGODB-OIDC ',
    'mongodb://h/?appName=x#&authMechanism=MONGODB-OIDC&authSource=$external',
    'mongodb://h/#?authMechanism=MONGODB-OIDC&authSource=$external',
  ])('detects OIDC in %s', (uri) => {
    expect(isOidcUri(uri)).toBe(true);
  });

  it.each([
    'mongodb://h:27017/',
    'mongodb://h/?authMechanism=SCRAM-SHA-256',
    'mongodb://u:pw@h/?authMechanism=MONGODB-X509',
    'mongodb://MONGODB-OIDC:pw@h/?authSource=admin',
    'mongodb://h/authMechanism=MONGODB-OIDC',
    'mongodb://h/?authMechanismProperties=ENVIRONMENT:MONGODB-OIDC',
    'mongodb://h/?appName=authMechanism=MONGODB-OIDC',
    'mongodb://h/?authMechanism=MONGODB-OIDC-EXTRA',
  ])('does not treat %s as OIDC', (uri) => {
    expect(isOidcUri(uri)).toBe(false);
  });

  it('reads a malformed escape as not OIDC instead of throwing', () => {
    expect(isOidcUri('mongodb://h/?authMechanism=MONGODB-OIDC%ZZ')).toBe(false);
    expect(isOidcUri('mongodb://h/?authMechanism=%E0%A4%A')).toBe(false);
    expect(isOidcUri('mongodb://h/?authMechanism=MONGODB%2DOIDC&appName=%ZZ')).toBe(true);
  });
});

describe('waiting-for-browser-login UI (#430 Task 15)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  const openEditorWith = async (uri: string) => {
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    await pickSelectOption('topology-select', /full uri string only/i);
    fireEvent.change(screen.getByLabelText(/connection uri/i), { target: { value: uri } });
  };

  /**
   * `test_connection_uri` never settles on its own — the real backend's own
   * call is in flight for exactly as long as the human login is (the login
   * runs inside the ping). `emit` drives its phase channel live, and `calls`
   * records every invoke so a test can assert on the exact args a later call
   * (e.g. `cancel_oidc_login`) was made with.
   */
  const startOidcTest = () => {
    let emitFn: (phase: string, status: string, message?: string) => void = () => {};
    const calls: { cmd: string; args: any }[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'test_connection_uri') {
        emitFn = (phase, status, message) => args.onPhase.onmessage({ phase, status, message });
        return new Promise(() => {});
      }
      if (cmd === 'cancel_oidc_login' || cmd === 'reopen_oidc_login') return Promise.resolve(null);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    return {
      emit: (phase: string, status: string, message?: string) => emitFn(phase, status, message),
      calls,
    };
  };

  const runToAuthenticateStart = async (test: ReturnType<typeof startOidcTest>) => {
    await waitFor(() => expect(test.calls.some((c) => c.cmd === 'test_connection_uri')).toBe(true));
    test.emit('parse', 'start'); test.emit('parse', 'ok');
    test.emit('resolve', 'start'); test.emit('resolve', 'ok');
    test.emit('connect', 'start'); test.emit('connect', 'ok');
    test.emit('ping', 'start');
    test.emit('authenticate', 'start');
  };

  it('shows the authenticate row only once the backend reports it', async () => {
    const test = startOidcTest();
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));
    await waitFor(() => expect(test.calls.some((c) => c.cmd === 'test_connection_uri')).toBe(true));

    test.emit('parse', 'start'); test.emit('parse', 'ok');
    test.emit('resolve', 'start'); test.emit('resolve', 'ok');
    test.emit('connect', 'start'); test.emit('connect', 'ok');
    test.emit('ping', 'start');

    await waitFor(() => expect(screen.getByTestId('test-step-ping')).toBeInTheDocument());
    expect(screen.queryByTestId('test-step-authenticate')).not.toBeInTheDocument();
    expect(screen.queryByText(/waiting for browser login/i)).not.toBeInTheDocument();

    test.emit('authenticate', 'start');

    expect(await screen.findByTestId('test-step-authenticate')).toBeInTheDocument();
    expect(screen.getByText(/waiting for browser login/i)).toBeInTheDocument();
  });

  it('offers cancel and reopen while the authenticate row is running, inserted before ping', async () => {
    const test = startOidcTest();
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));
    await runToAuthenticateStart(test);

    expect(await screen.findByRole('button', { name: /cancel login/i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /open browser again/i })).toBeInTheDocument();
    expect(screen.getByTestId('test-step-authenticate')).toHaveAttribute('data-status', 'running');

    const order = screen.getAllByTestId(/^test-step-/).map((el) => el.getAttribute('data-testid'));
    expect(order.indexOf('test-step-authenticate')).toBeLessThan(order.indexOf('test-step-ping'));
  });

  it('a SCRAM test never shows an authenticate row', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'test_connection_uri') {
        const emit = (phase: string, status: string) => args.onPhase.onmessage({ phase, status });
        for (const p of ['parse', 'resolve', 'connect', 'ping']) {
          emit(p, 'start');
          emit(p, 'ok');
        }
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));

    await waitFor(() => expect(screen.getByTestId('test-result-summary')).toBeInTheDocument());
    expect(screen.queryByText(/waiting for browser login/i)).not.toBeInTheDocument();
    expect(screen.queryByTestId('test-step-authenticate')).not.toBeInTheDocument();
  });

  it('cancelling the login invokes cancel_oidc_login with the same loginId sent to test_connection_uri', async () => {
    const test = startOidcTest();
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));
    await runToAuthenticateStart(test);

    fireEvent.click(await screen.findByRole('button', { name: /cancel login/i }));

    await waitFor(() => expect(test.calls.some((c) => c.cmd === 'cancel_oidc_login')).toBe(true));
    const testCall = test.calls.find((c) => c.cmd === 'test_connection_uri')!;
    const cancelCall = test.calls.find((c) => c.cmd === 'cancel_oidc_login')!;
    expect(typeof testCall.args.loginId).toBe('string');
    expect(cancelCall.args.loginId).toBe(testCall.args.loginId);
  });

  it('shows the localized reason for a failed login on its own row, never a raw locale key', async () => {
    const test = startOidcTest();
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));
    await runToAuthenticateStart(test);
    test.emit('authenticate', 'fail', 'auth.oidc.errors.timedOut');

    expect(await screen.findByText(/browser login expired/i)).toBeInTheDocument();
    expect(screen.queryByText('auth.oidc.errors.timedOut')).not.toBeInTheDocument();
  });

  it('never leaves the ping row spinning when the OIDC login inside it fails the whole test', async () => {
    mockInvoke.mockImplementation((cmd, args) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'test_connection_uri') {
        const emit = (phase: string, status: string, message?: string) => args.onPhase.onmessage({ phase, status, message });
        emit('parse', 'start'); emit('parse', 'ok');
        emit('resolve', 'start'); emit('resolve', 'ok');
        emit('connect', 'start'); emit('connect', 'ok');
        emit('ping', 'start');
        emit('authenticate', 'start');
        emit('authenticate', 'fail', 'auth.oidc.errors.timedOut');
        return Promise.reject('auth.oidc.errors.timedOut');
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));

    await waitFor(() => {
      expect(screen.getByTestId('test-step-authenticate')).toHaveAttribute('data-status', 'failed');
    });
    // Ping was already 'running' (its 'start' fired before the login failed
    // inside it) and never receives its own 'ok'/'fail' — it must not still
    // read 'running' once the test has concluded.
    expect(screen.getByTestId('test-step-ping')).not.toHaveAttribute('data-status', 'running');
  });

  it('closing the editor while a login is pending cancels it', async () => {
    const test = startOidcTest();
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));
    await runToAuthenticateStart(test);
    await screen.findByRole('button', { name: /cancel login/i });

    fireEvent.click(screen.getByRole('button', { name: /^cancel$/i }));

    await waitFor(() => expect(test.calls.some((c) => c.cmd === 'cancel_oidc_login')).toBe(true));
    const testCall = test.calls.find((c) => c.cmd === 'test_connection_uri')!;
    const cancelCall = test.calls.find((c) => c.cmd === 'cancel_oidc_login')!;
    expect(cancelCall.args.loginId).toBe(testCall.args.loginId);
  });

  it('translates a bare OIDC error key in the connect-error banner instead of showing it raw', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.reject('auth.oidc.errors.cancelled');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    expect(await screen.findByTestId('connect-error-summary')).toHaveTextContent(/login was cancelled/i);
    expect(screen.queryByText(/auth\.oidc\.errors\.cancelled/)).not.toBeInTheDocument();
  });

  // M11: every way the manager goes away must cancel a login still waiting
  // on the browser, or it runs on unobserved until the driver's 5 minutes
  // are up. App keeps the manager mounted and closes it through `isOpen`,
  // and the X, the footer Close and Escape all call `onClose` directly, so
  // the dialog's own `onOpenChange` never sees them.
  it('closing the manager while a test login is pending cancels it', async () => {
    const test = startOidcTest();
    const { rerender } = render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));
    await runToAuthenticateStart(test);
    await screen.findByRole('button', { name: /cancel login/i });

    rerender(<DialogProvider><ConnectionManager isOpen={false} onClose={() => {}} onConnect={() => {}} /></DialogProvider>);

    await waitFor(() => expect(test.calls.some((c) => c.cmd === 'cancel_oidc_login')).toBe(true));
    const testCall = test.calls.find((c) => c.cmd === 'test_connection_uri')!;
    const cancelCall = test.calls.find((c) => c.cmd === 'cancel_oidc_login')!;
    expect(cancelCall.args.loginId).toBe(testCall.args.loginId);
  });

  it('closing the manager while a list-view OIDC connect is pending cancels it', async () => {
    const calls: { cmd: string; args: any }[] = [];
    const profile = {
      id: 'p-oidc',
      name: 'Corp OIDC',
      uri: 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external',
      ssh: null,
      color_tag: null,
      oidc: null,
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'connect_db') return new Promise(() => {});
      if (cmd === 'cancel_oidc_login') return Promise.resolve(null);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    const { rerender } = render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click((await screen.findAllByText('Corp OIDC'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^connect$/i }));
    await screen.findByTestId('connect-cancel-login');

    rerender(<DialogProvider><ConnectionManager isOpen={false} onClose={() => {}} onConnect={() => {}} /></DialogProvider>);

    await waitFor(() => expect(calls.some((c) => c.cmd === 'cancel_oidc_login')).toBe(true));
    const connectCall = calls.find((c) => c.cmd === 'connect_db')!;
    const cancelCall = calls.find((c) => c.cmd === 'cancel_oidc_login')!;
    expect(cancelCall.args.loginId).toBe(connectCall.args.loginId);
  });

  // An imported URI may percent-encode the mechanism. The backend still starts
  // a browser login for it, so the connect must still carry a cancellable id.
  it('offers cancel for a saved profile whose URI percent-encodes the OIDC mechanism', async () => {
    const calls: { cmd: string; args: any }[] = [];
    const profile = {
      id: 'p-oidc-encoded',
      name: 'Encoded OIDC',
      uri: 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB%2DOIDC&authSource=%24external',
      ssh: null,
      color_tag: null,
      oidc: null,
    };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'connect_db') return new Promise(() => {});
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click((await screen.findAllByText('Encoded OIDC'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^connect$/i }));

    expect(await screen.findByTestId('connect-cancel-login')).toBeInTheDocument();
    const connectCall = calls.find((c) => c.cmd === 'connect_db')!;
    expect(typeof connectCall.args.loginId).toBe('string');
  });

  it('unmounting the manager while a test login is pending cancels it', async () => {
    const test = startOidcTest();
    const { unmount } = render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));
    await runToAuthenticateStart(test);
    await screen.findByRole('button', { name: /cancel login/i });

    unmount();

    const testCall = test.calls.find((c) => c.cmd === 'test_connection_uri')!;
    const cancelCall = test.calls.find((c) => c.cmd === 'cancel_oidc_login');
    expect(cancelCall?.args.loginId).toBe(testCall.args.loginId);
  });

  // OIDC messages are two sentences: what happened, then what to do. The
  // generic driver-error summary cuts at the first ". ", which hid exactly
  // the actionable half (M1).
  it('shows the whole OIDC message as the test result, not just its first sentence', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'test_connection_uri') return Promise.reject('auth.oidc.errors.tokenExchangeFailed');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));

    const summary = await screen.findByTestId('test-result-summary');
    expect(summary).toHaveTextContent(/could not exchange the login for a token/i);
    expect(summary).toHaveTextContent(/not through the connection's SOCKS5 proxy/i);
  });

  it('shows the whole OIDC message in the connect-error banner, not just its first sentence', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.reject('auth.oidc.errors.hostNotAllowed');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    const summary = await screen.findByTestId('connect-error-summary');
    expect(summary).toHaveTextContent(/not in the allowed hosts for OIDC/i);
    expect(summary).toHaveTextContent(/add it under allowed hosts/i);
  });

  // The key is kept and translated at render, so a result on screen follows
  // a language switch instead of staying in the language it arrived in (#32).
  it('re-renders an OIDC test result in the new language after a language switch', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'test_connection_uri') return Promise.reject('auth.oidc.errors.cancelled');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    const { i18next } = await import('@/lib/i18n');
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    await openEditorWith('mongodb://mock');
    fireEvent.click(screen.getByRole('button', { name: /test connection/i }));
    expect(await screen.findByTestId('test-result-summary')).toHaveTextContent('The login was cancelled.');

    try {
      await act(async () => { await i18next.changeLanguage('de'); });
      await waitFor(() =>
        expect(screen.getByTestId('test-result-summary')).toHaveTextContent('Die Anmeldung wurde abgebrochen.'),
      );
    } finally {
      await act(async () => { await i18next.changeLanguage('en'); });
    }
  });

  it('offers cancel and reopen while an OIDC connect (no phase stream) is in flight', async () => {
    let releaseConnect: (() => void) | undefined;
    const calls: { cmd: string; args: any }[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db') return new Promise((resolve) => { releaseConnect = () => resolve('conn-1'); });
      if (cmd === 'cancel_oidc_login' || cmd === 'reopen_oidc_login') return Promise.resolve(null);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.change(screen.getByTestId('host-list'), { target: { value: 'mongo.corp.example.com:27017' } });
    fireEvent.click(screen.getByRole('button', { name: /^authentication$/i }));
    await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);

    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    expect(await screen.findByRole('button', { name: /cancel login/i })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /open browser again/i })).toBeInTheDocument();
    const connectCall = calls.find((c) => c.cmd === 'connect_db')!;
    expect(typeof connectCall.args.loginId).toBe('string');

    releaseConnect?.();
  });

  it('does not duplicate cancel/reopen when a profile is selected behind an open OIDC editor connect', async () => {
    let releaseConnect: (() => void) | undefined;
    const profile = {
      id: 'p-oidc',
      name: 'Corp OIDC',
      uri: 'mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC&authSource=$external',
      ssh: null,
      color_tag: null,
      oidc: null,
    };
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'connect_db') return new Promise((resolve) => { releaseConnect = () => resolve('conn-1'); });
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click((await screen.findAllByText('Corp OIDC'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.click(screen.getByTestId('editor-connect-btn'));

    await screen.findByTestId('connect-cancel-login');
    // The list view behind the open editor dialog stays mounted (it's a
    // separate top-layer Dialog, not unmounted while the editor is open) —
    // without gating on `showEditDialog` it would render its own copy of
    // these buttons too, so `getByTestId` would find two.
    expect(screen.getAllByTestId('connect-cancel-login')).toHaveLength(1);
    expect(screen.getAllByTestId('connect-reopen-login')).toHaveLength(1);

    releaseConnect?.();
  });
});

describe('ConnectionManager: MQLens Server', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  it('opens on the server accounts when asked to', async () => {
    mockInvoke.mockImplementation((cmd) =>
      cmd === 'load_connection_profiles' || cmd === 'server_account_list'
        ? Promise.resolve([])
        : Promise.reject(new Error(`Unhandled mock: ${cmd}`)),
    );
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} showServerAccounts />);

    expect(await screen.findByRole('button', { name: 'Add server account' })).toBeInTheDocument();
  });

  it('connects through a server account as a server profile', async () => {
    mockInvoke.mockImplementation((cmd) => {
      switch (cmd) {
        case 'load_connection_profiles':
          return Promise.resolve([]);
        case 'server_account_list':
          return Promise.resolve([
            { id: 'a1', name: 'Work', url: 'https://mqlens.example.com', tenant: 'acme', email: 'dev@example.com', allowInsecureHttp: false, signedIn: true },
          ]);
        case 'server_list_connections':
          return Promise.resolve([{ id: 'c1', name: 'Orders', tags: [], deploymentKind: 'replica_set', opClasses: ['read'] }]);
        case 'server_connect':
          return Promise.resolve({ id: 'conn-9', mongoVersion: '8.0.0', opClasses: ['read'], mode: 'normal' });
        default:
          return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
      }
    });
    const onConnect = vi.fn();
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={onConnect} />);

    expect(mockInvoke.mock.calls.some(([c]) => c === 'server_account_list')).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: 'MQLens Server' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Connect to Orders' }));

    await waitFor(() =>
      expect(onConnect).toHaveBeenCalledWith('conn-9', 'Orders', '', 'server:a1:c1', undefined, 'normal'),
    );
  });
});

describe('OIDC refresh-token persistence (#439)', () => {
  it('defaults off and saves only the opt-in setting in the profile', async () => {
    const calls: any[] = [];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      return Promise.resolve(null);
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.click(screen.getByRole('button', { name: /^authentication$/i }));
    await pickSelectOption('auth-method-select', /oidc \(browser login\)/i);
    const toggle = screen.getByRole('checkbox', { name: 'Remember login in encrypted vault' });
    expect(toggle).not.toBeChecked();
    fireEvent.click(toggle);
    fireEvent.change(screen.getByLabelText('Display Name'), { target: { value: 'Remembered OIDC' } });
    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));
    await waitFor(() => {
      const profile = calls.find(c => c.cmd === 'save_connection_profile')?.args.profile;
      expect(profile?.oidc).toEqual({ remember_login: true });
      expect(profile?.uri).not.toContain('remember_login');
    });
  });

  it('restores the opt-in and forgets a saved profile login without sending tokens through IPC', async () => {
    const calls: any[] = [];
    const profile = { id: 'remembered', name: 'Remembered OIDC', uri: 'mongodb://localhost/?authMechanism=MONGODB-OIDC&authSource=$external', oidc: { remember_login: true } };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      return Promise.resolve(null);
    });
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click((await screen.findAllByText('Remembered OIDC'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.click(screen.getByRole('button', { name: /^authentication$/i }));
    expect(screen.getByRole('checkbox', { name: 'Remember login in encrypted vault' })).toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: 'Forget saved login' }));
    await waitFor(() => expect(calls.find(c => c.cmd === 'forget_oidc_login')?.args).toEqual({ profileId: 'remembered' }));
  });
});

describe('URI options survive an edit and are editable on the Advanced tab', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  // Options as a sorted multiset, so the test does not depend on the order
  // buildUri writes them in.
  const optionsOf = (uri: string) => (uri.split('?')[1] ?? '').split('&').filter(Boolean).sort();

  it('rebuilds every option a saved URI carried, including ones the form does not know', () => {
    const uri =
      'mongodb://alice:pw@h1:27017,h2:27017/shop?replicaSet=rs0&authSource=admin&authMechanism=SCRAM-SHA-256' +
      '&readPreference=secondary&readPreferenceTags=dc:ny,rack:1&readPreferenceTags=' +
      '&compressors=zlib&appName=reports&connectTimeoutMS=5000&serverSelectionTimeoutMS=8000' +
      '&socketTimeoutMS=60000&maxIdleTimeMS=120000&maxPoolSize=20&retryWrites=false' +
      '&w=majority&wtimeoutMS=2500&journal=true' +
      '&proxyHost=socks.internal&proxyPort=1081&proxyUsername=bob&proxyPassword=pp' +
      '&zlibCompressionLevel=6&maxConnecting=4';
    const rebuilt = buildUri({ ...baseConn, ...parseUriIntoFields(uri) });
    expect(optionsOf(rebuilt)).toEqual(optionsOf(uri));
  });

  it('reads legacy ssl spellings into the TLS fields, so unchecking them removes them', () => {
    const f = parseUriIntoFields(
      'mongodb://h:27017/?ssl=true&sslAllowInvalidCertificates=true&sslAllowInvalidHostnames=true&sslCAFile=%2Fca.pem&sslPEMKeyFile=%2Fc.pem&sslPEMKeyPassword=kp',
    );
    expect(f).toMatchObject({
      tlsMode: 'file', tlsCa: '/ca.pem', tlsClientCert: '/c.pem', tlsKeyPassword: 'kp',
      tlsAllowInvalidCerts: true, tlsAllowInvalidHosts: true, extraOptions: '',
    });
    const saved = buildUri({ ...baseConn, ...f, tlsAllowInvalidCerts: false, tlsAllowInvalidHosts: false });
    expect(saved).not.toMatch(/allowinvalid/i);
  });

  it('keeps the client certificate of an SRV connection, which is TLS without saying so', () => {
    const f = parseUriIntoFields('mongodb+srv://cluster.example.net/?sslPEMKeyFile=%2Fclient.pem&sslPEMKeyPassword=secret');
    const saved = buildUri({ ...baseConn, ...f });
    expect(saved).toContain('tlsCertificateKeyFile=%2Fclient.pem');
    expect(saved).toContain('tlsCertificateKeyFilePassword=secret');
  });

  it('keeps an explicit tls=false or ssl=false, which an SRV connection needs to stay off', () => {
    for (const uri of ['mongodb+srv://cluster0.example.net/app?tls=false', 'mongodb://h1:27017/?ssl=false']) {
      expect(buildUri({ ...baseConn, ...parseUriIntoFields(uri) })).toMatch(/[?&](tls|ssl)=false/);
    }
    // Turning TLS on in the form drops the override.
    const on = buildUri({ ...baseConn, ...parseUriIntoFields('mongodb+srv://cluster0.example.net/app?tls=false'), tlsMode: 'system' });
    expect(on).not.toMatch(/=false/);
  });

  it('lets a form control replace a kept option instead of writing it twice', () => {
    const lb = buildUri({ ...baseConn, ...parseUriIntoFields('mongodb://h1:27017/?loadBalanced=false'), loadBalanced: true });
    expect(optionsOf(lb).filter((o) => o.startsWith('loadBalanced'))).toEqual(['loadBalanced=true']);
    const zip = buildUri({ ...baseConn, ...parseUriIntoFields('mongodb://h1:27017/?compressors=zstd'), compression: 'zlib' });
    expect(optionsOf(zip).filter((o) => o.startsWith('compressors'))).toEqual(['compressors=zlib']);
    // Left alone, the kept value still rides through.
    expect(buildUri({ ...baseConn, ...parseUriIntoFields('mongodb://h1:27017/?compressors=zstd') })).toContain('compressors=zstd');
  });

  it('drops directConnection when load balancing, which the driver refuses together', () => {
    const uri = buildUri({ ...baseConn, ...parseUriIntoFields('mongodb://lb.example:27017/?directConnection=true'), loadBalanced: true });
    expect(optionsOf(uri)).toContain('loadBalanced=true');
    expect(uri).not.toMatch(/directConnection/i);
  });

  it('keeps authMechanismProperties it has no field for', () => {
    const uri = 'mongodb://svc%40REALM@kdc.example.com:27017/?authMechanism=GSSAPI&authSource=$external' +
      '&authMechanismProperties=SERVICE_NAME:mongo,CANONICALIZE_HOST_NAME:true';
    const rebuilt = buildUri({ ...baseConn, ...parseUriIntoFields(uri) });
    expect(optionsOf(rebuilt)).toEqual(optionsOf(uri));
  });

  it('does not add appName or timeouts to a saved URI that had none', () => {
    const rebuilt = buildUri({ ...baseConn, ...parseUriIntoFields('mongodb://h1:27017/?directConnection=true') });
    expect(optionsOf(rebuilt)).toEqual(['directConnection=true']);
  });

  it('keeps the read preference of a saved profile when only its name is edited', async () => {
    let savedProfile: any = null;
    const profile = { id: 'p-rp', name: 'Reports', uri: 'mongodb://h1:27017/?readPreference=secondary&retryWrites=false' };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await waitFor(() => expect(screen.getAllByText('Reports')[0]).toBeInTheDocument());
    fireEvent.click(screen.getAllByText('Reports')[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'Reports 2' } });
    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));

    await waitFor(() => expect(savedProfile).not.toBeNull());
    expect(optionsOf(savedProfile.uri)).toEqual(['readPreference=secondary', 'retryWrites=false']);
  });

  it('writes the read preference, timeouts, pool and write concern set on the Advanced tab', async () => {
    let savedProfile: any = null;
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.click(foldedTab('Driver Options'));

    await pickSelectOption('read-preference-select', /^nearest$/i);
    fireEvent.change(screen.getByLabelText(/read preference tags/i), { target: { value: 'dc:ny\n\n' } });
    fireEvent.change(screen.getByLabelText(/socket timeout/i), { target: { value: '45000' } });
    fireEvent.change(screen.getByLabelText(/max pool size/i), { target: { value: '50' } });
    fireEvent.change(screen.getByLabelText(/max idle time/i), { target: { value: '90000' } });
    await pickSelectOption('retry-writes-select', /^off$/i);
    fireEvent.change(screen.getByLabelText(/write concern \(w\)/i), { target: { value: 'majority' } });
    fireEvent.change(screen.getByLabelText(/write timeout/i), { target: { value: '1000' } });
    await pickSelectOption('journal-select', /^on$/i);
    fireEvent.click(screen.getByLabelText(/load balanced/i));
    fireEvent.change(screen.getByLabelText(/additional uri options/i), { target: { value: 'maxConnecting=3' } });
    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));

    await waitFor(() => expect(savedProfile).not.toBeNull());
    expect(optionsOf(savedProfile.uri)).toEqual(expect.arrayContaining([
      'readPreference=nearest',
      'readPreferenceTags=dc:ny',
      'socketTimeoutMS=45000',
      'maxPoolSize=50',
      'maxIdleTimeMS=90000',
      'retryWrites=false',
      'w=majority',
      'wtimeoutMS=1000',
      'journal=true',
      'loadBalanced=true',
      'maxConnecting=3',
      'appName=MQLens',
      'connectTimeoutMS=10000',
      'serverSelectionTimeoutMS=30000',
    ]));
    // Blank lines are skipped; an empty tag set is written as {} instead.
    expect(optionsOf(savedProfile.uri).filter((o) => o.startsWith('readPreferenceTags'))).toEqual(['readPreferenceTags=dc:ny']);
  });
});

describe('replica set and sharded members', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  const openNewEditor = async () => {
    let savedProfile: any = null;
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      if (cmd === 'discover_replica_set') {
        return Promise.resolve({ set_name: 'rs-prod', hosts: ['a.example:27017', 'b.example:27018'], arbiters: ['c.example:27019'] });
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    return () => savedProfile;
  };

  it('edits replica set members one row at a time', async () => {
    const saved = await openNewEditor();
    await pickSelectOption('topology-select', /^replica set$/i);
    fireEvent.change(screen.getByTestId('member-host-0'), { target: { value: 'm1.example' } });
    fireEvent.click(screen.getByRole('button', { name: /add member/i }));
    fireEvent.change(screen.getByTestId('member-host-1'), { target: { value: 'm2.example' } });
    fireEvent.change(screen.getByTestId('member-port-1'), { target: { value: '27018' } });
    fireEvent.click(screen.getByRole('button', { name: /add member/i }));
    fireEvent.change(screen.getByTestId('member-host-2'), { target: { value: 'gone.example' } });
    fireEvent.click(screen.getByRole('button', { name: /remove gone\.example/i }));
    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));

    await waitFor(() => expect(saved()).not.toBeNull());
    expect(saved().uri).toMatch(/^mongodb:\/\/m1\.example:27017,m2\.example:27018[/?]/);
  });

  it('fills the members and set name from Discover', async () => {
    await openNewEditor();
    await pickSelectOption('topology-select', /^replica set$/i);
    fireEvent.change(screen.getByTestId('member-host-0'), { target: { value: 'seed.example' } });
    fireEvent.click(screen.getByRole('button', { name: /discover/i }));

    await waitFor(() => expect(screen.getByTestId('member-host-1')).toHaveValue('b.example'));
    expect(mockInvoke).toHaveBeenCalledWith('discover_replica_set', { uri: expect.stringContaining('seed.example:27017') });
    expect(screen.getByTestId('member-host-0')).toHaveValue('a.example');
    expect(screen.getByTestId('member-port-1')).toHaveValue('27018');
    expect(screen.queryByTestId('member-host-2')).toBeNull();
    expect(screen.getByLabelText(/replica set name/i)).toHaveValue('rs-prod');
  });

  it('drops a Discover reply that arrives after its editor closed', async () => {
    await openNewEditor();
    let reply: (value: unknown) => void = () => {};
    mockInvoke.mockImplementation((cmd: string) =>
      cmd === 'discover_replica_set' ? new Promise((resolve) => { reply = resolve; }) : Promise.resolve([]),
    );
    await pickSelectOption('topology-select', /^replica set$/i);
    fireEvent.change(screen.getByTestId('member-host-0'), { target: { value: 'seed-a.example' } });
    fireEvent.click(screen.getByRole('button', { name: /discover/i }));
    fireEvent.click(screen.getByRole('button', { name: /^cancel$/i }));

    // Another editor is open by the time connection A's reply comes back.
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    await pickSelectOption('topology-select', /^replica set$/i);
    fireEvent.change(screen.getByTestId('member-host-0'), { target: { value: 'seed-b.example' } });
    await act(async () => reply({ set_name: 'rs-a', hosts: ['a.example:27017'], arbiters: [] }));

    expect(screen.getByTestId('member-host-0')).toHaveValue('seed-b.example');
    expect(screen.getByLabelText(/replica set name/i)).not.toHaveValue('rs-a');
  });

  it('keeps member edits made while Discover was running', async () => {
    await openNewEditor();
    let reply: (value: unknown) => void = () => {};
    mockInvoke.mockImplementation((cmd: string) =>
      cmd === 'discover_replica_set' ? new Promise((resolve) => { reply = resolve; }) : Promise.resolve([]),
    );
    await pickSelectOption('topology-select', /^replica set$/i);
    fireEvent.change(screen.getByTestId('member-host-0'), { target: { value: 'seed-a.example' } });
    fireEvent.click(screen.getByRole('button', { name: /discover/i }));
    fireEvent.change(screen.getByTestId('member-host-0'), { target: { value: 'seed-b.example' } });
    await act(async () => reply({ set_name: 'rs-a', hosts: ['a.example:27017'], arbiters: [] }));

    expect(screen.getByTestId('member-host-0')).toHaveValue('seed-b.example');
    expect(screen.getByLabelText(/replica set name/i)).not.toHaveValue('rs-a');
  });

  it('says so when Discover finds no replica set', async () => {
    await openNewEditor();
    mockInvoke.mockImplementation((cmd: string) =>
      cmd === 'discover_replica_set' ? Promise.resolve({ set_name: null, hosts: [], arbiters: [] }) : Promise.resolve([]),
    );
    await pickSelectOption('topology-select', /^replica set$/i);
    fireEvent.click(screen.getByRole('button', { name: /discover/i }));
    expect(await screen.findByText(/not a replica set member/i)).toBeInTheDocument();
  });

  it('keeps the single host field for a standalone server', async () => {
    await openNewEditor();
    expect(screen.getByTestId('host-list')).toBeInTheDocument();
    expect(screen.queryByTestId('member-host-0')).toBeNull();
  });
});

describe('Discover cannot be steered by what a server reports', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  it('encodes the replica set name so it cannot add URI options', () => {
    const uri = buildUri({ ...baseConn, topology: 'replicaSet', replicaSetName: 'rs0&tlsAllowInvalidCertificates=true' });
    expect(uri).toContain('replicaSet=rs0%26tlsAllowInvalidCertificates%3Dtrue');
    expect(uri).not.toContain('&tlsAllowInvalidCertificates=true');
    expect(parseUriIntoFields(uri).replicaSetName).toBe('rs0&tlsAllowInvalidCertificates=true');
  });

  it('drops reported members that are not a plain host:port', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'discover_replica_set') {
        return Promise.resolve({ set_name: 'rs0', hosts: ['ok.example:27017', 'evil.example/?tls=false:1', 'u@x.example:27017', 'noport.example'], arbiters: [] });
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    await pickSelectOption('topology-select', /^replica set$/i);
    fireEvent.click(screen.getByRole('button', { name: /discover/i }));

    await waitFor(() => expect(screen.getByTestId('member-host-0')).toHaveValue('ok.example'));
    expect(screen.queryByTestId('member-host-1')).toBeNull();
  });

  it('is unavailable while an SSH tunnel is on, since it would bypass the tunnel', async () => {
    mockInvoke.mockImplementation((cmd: string) => (cmd === 'load_connection_profiles' ? Promise.resolve([]) : Promise.reject(new Error(cmd))));
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    await pickSelectOption('topology-select', /^replica set$/i);
    fireEvent.click(foldedTab('SSH Tunnel'));
    fireEvent.click(screen.getByLabelText(/enable ssh tunnel/i));
    fireEvent.click(screen.getByRole('button', { name: /^server$/i }));
    expect(screen.getByRole('button', { name: /discover/i })).toBeDisabled();
  });
});

describe('a saved connection without its password', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  const profile = { id: 'p-nopw', name: 'Ask me', uri: 'mongodb://alice@db.example:27017/?authMechanism=SCRAM-SHA-256' };
  const mount = (onConnect = vi.fn()) => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'connect_db') return Promise.resolve('conn-1');
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={onConnect} />);
    return onConnect;
  };

  it('asks for the password at connect and does not keep it', async () => {
    const onConnect = mount();
    fireEvent.click((await screen.findAllByText('Ask me'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^connect$/i }));

    const input = await screen.findByTestId('dialog-input');
    expect(input).toHaveAttribute('type', 'password');
    fireEvent.change(input, { target: { value: 'p@ss' } });
    fireEvent.keyDown(input, { key: 'Enter' });

    await waitFor(() => expect(onConnect).toHaveBeenCalled());
    expect(mockInvoke).toHaveBeenCalledWith('connect_db', expect.objectContaining({ uri: 'mongodb://alice:p%40ss@db.example:27017/?authMechanism=SCRAM-SHA-256' }));
    // The session is recorded under the saved URI, not one carrying the password.
    expect(onConnect.mock.calls[0][2]).toBe(profile.uri);
  });

  it('asks for the password when connecting from the editor, and does not keep it', async () => {
    const onConnect = mount();
    fireEvent.click((await screen.findAllByText('Ask me'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.click(await screen.findByTestId('editor-connect-btn'));

    const input = await screen.findByTestId('dialog-input');
    expect(input).toHaveAttribute('type', 'password');
    fireEvent.change(input, { target: { value: 'p@ss' } });
    fireEvent.keyDown(input, { key: 'Enter' });

    await waitFor(() => expect(onConnect).toHaveBeenCalled());
    expect(mockInvoke).toHaveBeenCalledWith('connect_db', expect.objectContaining({ uri: 'mongodb://alice:p%40ss@db.example:27017/?authMechanism=SCRAM-SHA-256' }));
    expect(onConnect.mock.calls[0][2]).toBe(profile.uri);
  });

  it('does not connect from the editor when the password prompt is cancelled', async () => {
    const onConnect = mount();
    fireEvent.click((await screen.findAllByText('Ask me'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.click(await screen.findByTestId('editor-connect-btn'));
    await screen.findByTestId('dialog-input');
    fireEvent.click(screen.getByRole('button', { name: /^cancel$/i }));

    await waitFor(() => expect(screen.queryByTestId('dialog-input')).toBeNull());
    expect(mockInvoke).not.toHaveBeenCalledWith('connect_db', expect.anything());
    expect(onConnect).not.toHaveBeenCalled();
    expect(screen.getByTestId('editor-connect-btn')).not.toBeDisabled();
  });

  it('does not connect when the password prompt is cancelled', async () => {
    const onConnect = mount();
    fireEvent.click((await screen.findAllByText('Ask me'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^connect$/i }));
    await screen.findByTestId('dialog-input');
    fireEvent.click(screen.getByRole('button', { name: /^cancel$/i }));

    await waitFor(() => expect(screen.queryByTestId('dialog-input')).toBeNull());
    expect(mockInvoke).not.toHaveBeenCalledWith('connect_db', expect.anything());
    expect(onConnect).not.toHaveBeenCalled();
  });
});

describe('a client certificate with an encrypted key', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  it('reads the key passphrase, under either name, into its own field', () => {
    for (const name of ['tlsCertificateKeyFilePassword', 'sslClientCertificateKeyPassword']) {
      const f = parseUriIntoFields(`mongodb://h:27017/?tls=true&tlsCertificateKeyFile=%2Fc.pem&${name}=k%20p`);
      expect(f.tlsClientCert).toBe('/c.pem');
      expect(f.tlsKeyPassword).toBe('k p');
      expect(f.extraOptions).toBe('');
    }
  });

  it('writes the passphrase only beside a client certificate with TLS on', () => {
    // ' ( ) ! * ~ are left alone by encodeURIComponent but end a URI in
    // free text, so redaction could stop inside the passphrase.
    expect(buildUri({ ...baseConn, tlsMode: 'system', tlsClientCert: '/c.pem', tlsKeyPassword: "a'b(c)d!e*f~" }))
      .toContain('tlsCertificateKeyFilePassword=a%27b%28c%29d%21e%2Af%7E');
    const withCert = buildUri({ ...baseConn, tlsMode: 'system', tlsClientCert: '/c.pem', tlsKeyPassword: 'k p' });
    expect(withCert).toContain('tlsCertificateKeyFilePassword=k%20p');
    expect(buildUri({ ...baseConn, tlsMode: 'system', tlsKeyPassword: 'k p' })).not.toContain('tlsCertificateKeyFilePassword');
    expect(buildUri({ ...baseConn, tlsMode: 'off', tlsClientCert: '/c.pem', tlsKeyPassword: 'k p' })).not.toContain('tlsCertificateKeyFilePassword');
  });

  it('sets the client certificate and its passphrase on the TLS tab', async () => {
    let savedProfile: any = null;
    const profile = { id: 'p-tls', name: 'Secure', uri: 'mongodb://h1:27017/?tls=true' };
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click((await screen.findAllByText('Secure'))[0]);
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.click(foldedTab('TLS / SSL'));
    fireEvent.change(screen.getByLabelText(/client certificate/i), { target: { value: '/keys/client.pem' } });
    const passphrase = screen.getByLabelText(/key passphrase/i);
    expect(passphrase).toHaveAttribute('type', 'password');
    fireEvent.change(passphrase, { target: { value: 'hunter2' } });
    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));

    await waitFor(() => expect(savedProfile).not.toBeNull());
    expect(savedProfile.uri).toContain('tlsCertificateKeyFile=%2Fkeys%2Fclient.pem');
    expect(savedProfile.uri).toContain('tlsCertificateKeyFilePassword=hunter2');
  });
});

describe('the connection table', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  const profiles = [
    { id: 'p-b', name: 'Billing', uri: 'mongodb://bob:pw@billing.db:27017/?authMechanism=SCRAM-SHA-256' },
    { id: 'p-a', name: 'Analytics', uri: 'mongodb+srv://an.example.net/' },
    { id: 'p-c', name: 'Cache', uri: 'mongodb://localhost:27017' },
  ];
  const mount = () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(profiles);
      if (cmd === 'load_connection_folders') return Promise.resolve([]);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
  };
  const names = () => within(screen.getByTestId('connection-table')).getAllByTestId('connection-row-name').map(el => el.textContent);

  it('lists every connection with its server and security, never a password', async () => {
    localStorage.setItem('mqlens.lastConnected', JSON.stringify({ 'p-b': Date.now() - 60_000 }));
    mount();
    await screen.findByTestId('connection-table');
    const table = screen.getByTestId('connection-table');
    expect(names()).toEqual(['Analytics', 'Billing', 'Cache']);
    expect(within(table).getByText('billing.db:27017')).toBeInTheDocument();
    expect(within(table).getByText(/an\.example\.net \(SRV\)/)).toBeInTheDocument();
    expect(within(table).getByText(/bob · SCRAM-SHA-256/)).toBeInTheDocument();
    expect(table.textContent).not.toContain('pw@');
    expect(within(table).getAllByText(/never/i)).toHaveLength(2);
  });

  it('sorts by a column header and reverses on a second click', async () => {
    localStorage.setItem('mqlens.lastConnected', JSON.stringify({ 'p-c': 3000, 'p-a': 1000 }));
    mount();
    await screen.findByTestId('connection-table');
    fireEvent.click(screen.getByRole('button', { name: /^name/i }));
    expect(names()).toEqual(['Analytics', 'Billing', 'Cache']);
    fireEvent.click(screen.getByRole('button', { name: /^name/i }));
    expect(names()).toEqual(['Cache', 'Billing', 'Analytics']);
    fireEvent.click(screen.getByRole('button', { name: /last connected/i }));
    // Most recent first; never-connected last.
    expect(names()).toEqual(['Cache', 'Analytics', 'Billing']);
  });

  it('says why a connect from a table row failed', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(profiles);
      if (cmd === 'load_connection_folders') return Promise.resolve([]);
      if (cmd === 'connect_db') return Promise.reject('server selection timed out');
      return Promise.resolve([]);
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    await screen.findByTestId('connection-table');
    fireEvent.doubleClick(within(screen.getByTestId('connection-table')).getByText('Cache'));
    expect(await screen.findByTestId('connect-feedback')).toHaveTextContent(/timed out/i);
  });
});

describe('connection and folder context menus', () => {
  const profiles = [
    { id: 'p-1', name: 'Orders', uri: 'mongodb://ann:pw@orders.db:27017/?authMechanism=SCRAM-SHA-256' },
    { id: 'p-2', name: 'Logs', uri: 'mongodb://logs.db:27017' },
  ];
  const folders = [
    { id: 'f-prod', name: 'Production', parentId: null },
    { id: 'f-old', name: 'Old', parentId: null },
  ];
  const storedMap = () => JSON.parse(localStorage.getItem('mqlens_profile_folders') ?? '{}');
  const storedFolders = () => JSON.parse(localStorage.getItem('mqlens_folders') ?? '[]');

  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    localStorage.setItem('mqlens_folders', JSON.stringify(folders));
    localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-2': 'f-old' }));
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(profiles);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
  });

  const mount = () => render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
  const row = async (name: string) => (await screen.findAllByText(name))[0];

  it('copies a connection URI without its password', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    mount();
    fireEvent.contextMenu(await row('Orders'));
    fireEvent.click(await screen.findByRole('menuitem', { name: /copy uri/i }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('mongodb://ann@orders.db:27017/?authMechanism=SCRAM-SHA-256'));
  });

  it('moves a connection to a folder from its menu', async () => {
    mount();
    fireEvent.contextMenu(await row('Orders'));
    fireEvent.click(await screen.findByRole('menuitem', { name: /move to folder/i }));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Production' }));
    await waitFor(() => expect(storedMap()).toEqual({ 'p-1': 'f-prod', 'p-2': 'f-old' }));
  });

  it('moves a connection to a folder by dragging it there', async () => {
    mount();
    const source = (await row('Orders')).closest('[draggable="true"]')!;
    fireEvent.dragStart(source);
    fireEvent.drop(screen.getByText('Production').closest('[data-folder-id]')!);
    await waitFor(() => expect(storedMap()['p-1']).toBe('f-prod'));
  });

  it('renames a folder', async () => {
    mount();
    fireEvent.contextMenu(await row('Production'));
    fireEvent.click(await screen.findByRole('menuitem', { name: /rename folder/i }));
    const input = await screen.findByTestId('dialog-input');
    fireEvent.change(input, { target: { value: 'Prod EU' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => expect(storedFolders().find((f: any) => f.id === 'f-prod').name).toBe('Prod EU'));
  });

  it('deletes a folder and keeps its connections at the root', async () => {
    mount();
    fireEvent.contextMenu(await row('Old'));
    fireEvent.click(await screen.findByRole('menuitem', { name: /delete folder/i }));
    fireEvent.click(await screen.findByRole('button', { name: /^delete$/i }));
    await waitFor(() => expect(storedFolders().map((f: any) => f.id)).toEqual(['f-prod']));
    expect(storedMap()).toEqual({});
    expect(await row('Logs')).toBeInTheDocument();
  });
});

describe('exporting an SRV connection as a seed list', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  const mount = (profile: { id: string; name: string; uri: string }, resolve: (uri: string) => Promise<string>) => {
    mockInvoke.mockImplementation((cmd: string, args?: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([profile]);
      if (cmd === 'resolve_srv_seed_list') return resolve(args.uri);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
  };
  const preview = () => screen.getByTestId('export-uri-preview').textContent;

  it('resolves the SRV record and exports the hosts, still without the password', async () => {
    mount({ id: 'p-srv', name: 'Atlas', uri: 'mongodb+srv://u:pw@cluster0.x.net/app' }, async () => 'mongodb://u:pw@a.x.net:27017,b.x.net:27017/app?tls=true');
    fireEvent.click(await screen.findByTestId('export-uri-btn'));
    expect(preview()).toBe('mongodb+srv://u@cluster0.x.net/app');
    fireEvent.click(screen.getByTestId('export-seed-list'));
    await waitFor(() => expect(preview()).toBe('mongodb://u@a.x.net:27017,b.x.net:27017/app?tls=true'));
    expect(mockInvoke).toHaveBeenCalledWith('resolve_srv_seed_list', { uri: 'mongodb+srv://u:pw@cluster0.x.net/app' });
  });

  it('says so and keeps the SRV form when the lookup fails', async () => {
    mount({ id: 'p-srv', name: 'Atlas', uri: 'mongodb+srv://cluster0.x.net/' }, async () => { throw 'no such host'; });
    fireEvent.click(await screen.findByTestId('export-uri-btn'));
    fireEvent.click(screen.getByTestId('export-seed-list'));
    expect(await screen.findByText(/could not resolve.*no such host/i)).toBeInTheDocument();
    expect(preview()).toBe('mongodb+srv://cluster0.x.net/');
  });

  it('holds Copy and Save until the seed list is resolved', async () => {
    let finish: (uri: string) => void = () => {};
    mount({ id: 'p-srv', name: 'Atlas', uri: 'mongodb+srv://cluster0.x.net/' }, () => new Promise(r => { finish = r; }));
    fireEvent.click(await screen.findByTestId('export-uri-btn'));
    fireEvent.click(screen.getByTestId('export-seed-list'));
    expect(screen.getByTestId('export-copy-btn')).toBeDisabled();
    expect(screen.getByTestId('export-save-btn')).toBeDisabled();
    await act(async () => finish('mongodb://a.x.net:27017/?tls=true'));
    expect(screen.getByTestId('export-copy-btn')).toBeEnabled();
    expect(screen.getByTestId('export-save-btn')).toBeEnabled();
  });

  it('offers no conversion for a connection that is not SRV', async () => {
    mount({ id: 'p-plain', name: 'Plain', uri: 'mongodb://h:27017' }, async () => '');
    fireEvent.click(await screen.findByTestId('export-uri-btn'));
    expect(screen.queryByTestId('export-seed-list')).toBeNull();
  });
});

describe("reusing another connection's SSH tunnel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  const bastion = { enabled: true, host: 'bastion.example', port: 2222, user: 'ops', auth: { type: 'key', path: '/keys/ops', passphrase: 'kp' } };

  it('copies the chosen tunnel into a new connection', async () => {
    let savedProfile: any = null;
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') {
        return Promise.resolve([
          { id: 'p-a', name: 'Orders', uri: 'mongodb://10.0.0.5:27017', ssh: bastion },
          { id: 'p-b', name: 'Plain', uri: 'mongodb://localhost:27017' },
        ]);
      }
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });

    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.click(foldedTab('SSH Tunnel'));
    fireEvent.click(screen.getByLabelText(/enable ssh tunnel/i));
    await pickSelectOption('ssh-reuse-select', /orders \(ops@bastion\.example:2222\)/i);
    expect(screen.getByLabelText(/ssh server host/i)).toHaveValue('bastion.example');
    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));

    await waitFor(() => expect(savedProfile).not.toBeNull());
    expect(savedProfile.ssh).toEqual(bastion);
  });
});

describe('the manager laid out as one filterable connection table', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  const profiles = [
    { id: 'p-b', name: 'Billing', uri: 'mongodb://bob:pw@billing.db:27017/?authMechanism=SCRAM-SHA-256' },
    { id: 'p-a', name: 'Analytics', uri: 'mongodb+srv://an.example.net/' },
    { id: 'p-c', name: 'Cache', uri: 'mongodb://localhost:27017' },
  ];
  const mount = (list: any[] = profiles) => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve(list);
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
  };
  const table = () => screen.getByTestId('connection-table');

  it('keeps every toolbar action on screen, greyed out until a connection is picked', async () => {
    mount([]);
    await screen.findByTestId('connection-table');
    for (const name of [/^edit$/i, /^duplicate$/i, /^delete$/i, /^export uri$/i, /^connect$/i]) {
      expect(screen.getByRole('button', { name })).toBeDisabled();
    }
    // Importing needs no selection, so an empty list can still be filled.
    expect(screen.getByTestId('import-uri-toolbar-btn')).toBeEnabled();
    expect(screen.getByTestId('export-all-uris-btn')).toBeDisabled();
  });

  it('sets the red Delete label in the same small type as the other toolbar labels', async () => {
    mount([]);
    await screen.findByTestId('connection-table');
    // The destructive colour must not knock out the label's font size.
    const sizes = (name: RegExp) =>
      within(screen.getByRole('button', { name })).getByText(name).className.split(' ').filter((c) => /^text-(ui-|\[)/.test(c));
    expect(sizes(/^edit$/i)).not.toEqual([]);
    expect(sizes(/^delete$/i)).toEqual(sizes(/^edit$/i));
  });

  it('keeps the column headers over an empty list', async () => {
    mount([]);
    expect(within(await screen.findByTestId('connection-table')).getByRole('button', { name: /^name/i })).toBeInTheDocument();
    expect(within(table()).getByText(/no saved connections/i)).toBeInTheDocument();
  });

  it('counts the connections the filter matches', async () => {
    mount();
    expect(await screen.findByTestId('match-count')).toHaveTextContent('3 matches');
    fireEvent.change(screen.getByPlaceholderText(/filter connections/i), { target: { value: 'cache' } });
    expect(screen.getByTestId('match-count')).toHaveTextContent('1 match');
  });

  it('shows folders as rows of the table, with their connections nested under them', async () => {
    localStorage.setItem('mqlens_folders', JSON.stringify([{ id: 'f-fin', name: 'Finance', parentId: null }]));
    localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-b': 'f-fin' }));
    mount();
    const folderRow = await within(await screen.findByTestId('connection-table')).findByText('Finance');
    expect(within(table()).queryByText('Billing')).toBeNull();
    expect(within(table()).getByText('Cache')).toBeInTheDocument();
    fireEvent.click(folderRow);
    expect(within(table()).getByText('Billing')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /table view/i })).toBeNull();
    expect(screen.queryByRole('button', { name: /tree view/i })).toBeNull();
  });

  it('opens the folders that hold a filter’s matches and drops the ones that hold none', async () => {
    localStorage.setItem('mqlens_folders', JSON.stringify([
      { id: 'f-fin', name: 'Finance', parentId: null },
      { id: 'f-ops', name: 'Ops', parentId: null },
    ]));
    localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-b': 'f-fin', 'p-c': 'f-ops' }));
    mount();
    await within(await screen.findByTestId('connection-table')).findByText('Finance');
    fireEvent.change(screen.getByPlaceholderText(/filter connections/i), { target: { value: 'bill' } });
    // The match count must point at a row the user can see, not one in a closed folder.
    expect(within(table()).getByText('Billing')).toBeInTheDocument();
    expect(within(table()).queryByText('Ops')).toBeNull();
    // Clearing the filter puts the folders back as the user left them.
    fireEvent.change(screen.getByPlaceholderText(/filter connections/i), { target: { value: '' } });
    expect(within(table()).getByText('Ops')).toBeInTheDocument();
    expect(within(table()).queryByText('Billing')).toBeNull();
  });

  it('shows the picked connection’s URI, password hidden, beside Connect', async () => {
    mount();
    fireEvent.click(await within(await screen.findByTestId('connection-table')).findByText('Billing'));
    const uri = screen.getByTestId('selected-uri');
    expect(uri).toHaveTextContent('billing.db:27017');
    expect(uri.textContent).not.toContain('pw@');
    expect(screen.getByRole('button', { name: /^connect$/i })).toBeEnabled();
  });

  it('exports one connection’s URI from its row menu', async () => {
    mount();
    fireEvent.contextMenu(await within(await screen.findByTestId('connection-table')).findByText('Cache'));
    fireEvent.click(await screen.findByRole('menuitem', { name: /export uri/i }));
    expect(await screen.findByTestId('export-uri-preview')).toHaveTextContent('mongodb://localhost:27017');
  });
});

describe('the connection editor laid out as a tabbed form', () => {
  let savedProfile: any;
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    savedProfile = null;
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'save_connection_profile') {
        savedProfile = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
  });
  const openNew = async () => {
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.change(screen.getByLabelText(/display name/i), { target: { value: 'Edited' } });
  };
  const save = async () => {
    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));
    await waitFor(() => expect(savedProfile).not.toBeNull());
  };

  it('offers a DNS seedlist as a connection type, which writes a mongodb+srv URI', async () => {
    await openNew();
    expect(screen.queryByTestId('protocol-select')).toBeNull();
    await pickSelectOption('topology-select', /dns seedlist/i);
    fireEvent.change(screen.getByTestId('host-list'), { target: { value: 'cluster0.abcd.mongodb.net' } });
    await save();
    expect(savedProfile.uri).toMatch(/^mongodb\+srv:\/\/cluster0\.abcd\.mongodb\.net/);
  });

  it('turns a seedlist back into a plain mongodb URI when another type is picked', async () => {
    await openNew();
    await pickSelectOption('topology-select', /dns seedlist/i);
    await pickSelectOption('topology-select', /^standalone/i);
    await save();
    expect(savedProfile.uri).toMatch(/^mongodb:\/\/localhost:27017/);
  });

  it('keeps the colour swatches in a popover on the colour button', async () => {
    await openNew();
    expect(screen.queryByTestId('color-swatch-blue')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /color tag/i }));
    fireEvent.click(await screen.findByTestId('color-swatch-blue'));
    await save();
    expect(savedProfile.color_tag).toBe('#3b82f6');
  });

  it('closes only the colour popover on Escape, keeping the editor and what was typed', async () => {
    await openNew();
    fireEvent.click(screen.getByRole('button', { name: /color tag/i }));
    const swatch = await screen.findByTestId('color-swatch-blue');
    fireEvent.keyDown(swatch, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByTestId('color-swatch-blue')).toBeNull());
    expect(screen.getByLabelText(/display name/i)).toHaveValue('Edited');
  });

  it('lets Escape close the manager after the editor was cancelled with its colour popover open', async () => {
    const onClose = vi.fn();
    render(<ConnectionManager isOpen={true} onClose={onClose} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.click(screen.getByRole('button', { name: /color tag/i }));
    await screen.findByTestId('color-swatch-blue');
    fireEvent.click(screen.getByRole('button', { name: /^cancel$/i }));
    await waitFor(() => expect(screen.queryByLabelText(/display name/i)).toBeNull());
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).toHaveBeenCalled();
  });

  it('puts From URI and To URI on the Server tab', async () => {
    await openNew();
    expect(screen.getByTestId('import-uri-btn')).toBeInTheDocument();
    expect(screen.getByTestId('editor-export-uri-btn')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /^authentication$/i }));
    expect(screen.queryByTestId('import-uri-btn')).toBeNull();
    expect(screen.queryByTestId('editor-export-uri-btn')).toBeNull();
  });

  it('describes only the connection mode that is picked', async () => {
    await openNew();
    expect(screen.getByText('Full read/write')).toBeInTheDocument();
    expect(screen.queryByText('Blocks all writes')).toBeNull();
    fireEvent.click(screen.getByTestId('connection-mode-read_only'));
    expect(screen.getByText('Blocks all writes')).toBeInTheDocument();
    expect(screen.queryByText('Full read/write')).toBeNull();
  });

  it('lists the authentication methods in the usual order', async () => {
    await openNew();
    fireEvent.click(screen.getByRole('button', { name: /^authentication$/i }));
    fireEvent.click(screen.getByTestId('auth-method-select'));
    const options = (await screen.findAllByRole('option')).map(o => o.textContent);
    expect(options).toEqual([
      'None (Guest Access)', 'SCRAM-SHA-256 (Default)', 'SCRAM-SHA-1', 'x.509 Client Certificate',
      'GSSAPI (Kerberos)', 'LDAP (PLAIN)', 'MONGODB-AWS (IAM)', 'OIDC (browser login)',
    ]);
  });

  it('stacks user name, password and authentication database, in that order', async () => {
    await openNew();
    fireEvent.click(screen.getByRole('button', { name: /^authentication$/i }));
    await pickSelectOption('auth-method-select', /scram-sha-256/i);
    const user = screen.getByLabelText(/^username$/i);
    const pass = screen.getByLabelText(/^password$/i);
    const db = screen.getByLabelText(/authentication database/i);
    expect(user.compareDocumentPosition(pass) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(pass.compareDocumentPosition(db) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('turns TLS on with a checkbox and picks the CA source with radio buttons', async () => {
    await openNew();
    fireEvent.click(foldedTab('TLS / SSL'));
    const useTls = screen.getByLabelText(/use tls/i);
    expect(useTls).not.toBeChecked();
    expect(screen.getByLabelText(/client certificate/i)).toBeDisabled();
    expect(screen.getByRole('radio', { name: /own ca file/i })).toBeDisabled();
    fireEvent.click(useTls);
    expect(screen.getByRole('radio', { name: /operating system/i })).toBeChecked();
    fireEvent.click(screen.getByRole('radio', { name: /own ca file/i }));
    fireEvent.change(screen.getByLabelText(/ca file path/i), { target: { value: '/ca.pem' } });
    await save();
    expect(savedProfile.uri).toContain('tls=true');
    expect(savedProfile.uri).toContain('tlsCAFile=%2Fca.pem');
  });

  it('keeps the own CA file choice when TLS is turned off and on again', async () => {
    await openNew();
    fireEvent.click(foldedTab('TLS / SSL'));
    const useTls = screen.getByLabelText(/use tls/i);
    fireEvent.click(useTls);
    fireEvent.click(screen.getByRole('radio', { name: /own ca file/i }));
    fireEvent.change(screen.getByLabelText(/ca file path/i), { target: { value: '/ca.pem' } });
    fireEvent.click(useTls);
    fireEvent.click(useTls);
    expect(screen.getByRole('radio', { name: /own ca file/i })).toBeChecked();
    await save();
    expect(savedProfile.uri).toContain('tlsCAFile=%2Fca.pem');
  });

  it('keeps SSH and proxy fields on screen, disabled, while they are off', async () => {
    await openNew();
    fireEvent.click(foldedTab('SSH Tunnel'));
    expect(screen.getByLabelText(/ssh server host/i)).toBeDisabled();
    fireEvent.click(screen.getByLabelText(/enable ssh tunnel/i));
    expect(screen.getByLabelText(/ssh server host/i)).toBeEnabled();
    fireEvent.click(foldedTab('Proxy'));
    expect(screen.getByLabelText(/^proxy host$/i)).toBeDisabled();
    fireEvent.click(screen.getByLabelText(/enable socks5/i));
    expect(screen.getByLabelText(/^proxy host$/i)).toBeEnabled();
  });
});

describe('custom connection order', () => {
  const profiles = [
    { id: 'p-b', name: 'Billing', uri: 'mongodb://billing.db:27017' },
    { id: 'p-a', name: 'Analytics', uri: 'mongodb://an.db:27017' },
    { id: 'p-c', name: 'Cache', uri: 'mongodb://localhost:27017' },
  ];
  let list: any[];
  const storedOrder = () => JSON.parse(localStorage.getItem('mqlens_connection_order') ?? 'null');
  const storedMap = () => JSON.parse(localStorage.getItem('mqlens_profile_folders') ?? '{}');
  const storedFolderIds = () => JSON.parse(localStorage.getItem('mqlens_folders') ?? '[]').map((f: any) => f.id);
  const names = () => within(screen.getByTestId('connection-table')).getAllByTestId('connection-row-name').map(el => el.textContent);

  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    list = [...profiles];
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([...list]);
      if (cmd === 'save_connection_profile') {
        const i = list.findIndex(p => p.id === args.profile.id);
        if (i === -1) list.push(args.profile);
        else list[i] = args.profile;
        return Promise.resolve();
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
  });
  const mount = () => render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
  const pick = async (name: string) => fireEvent.click(await within(await screen.findByTestId('connection-table')).findByText(name));
  // jsdom rows have no height, so every drop lands on the top half: "before".
  const drag = (from: Element, to: Element) => {
    fireEvent.dragStart(from);
    fireEvent.dragOver(to);
    fireEvent.drop(to);
  };

  it('opens in the custom order, which is name order until the user reorders', async () => {
    mount();
    await screen.findByTestId('connection-table');
    expect(names()).toEqual(['Analytics', 'Billing', 'Cache']);
    expect(storedOrder()).toBeNull();
  });

  it('goes back to the custom order on a third header click', async () => {
    localStorage.setItem('mqlens_connection_order', JSON.stringify(['p-c', 'p-a', 'p-b']));
    mount();
    await screen.findByTestId('connection-table');
    expect(names()).toEqual(['Cache', 'Analytics', 'Billing']);
    const header = screen.getByRole('button', { name: /^name/i });
    fireEvent.click(header);
    fireEvent.click(header);
    expect(names()).toEqual(['Cache', 'Billing', 'Analytics']);
    fireEvent.click(header);
    expect(names()).toEqual(['Cache', 'Analytics', 'Billing']);
  });

  it('moves the picked connection with the toolbar Move up / Move down, writing the full order', async () => {
    mount();
    await pick('Cache');
    expect(screen.getByRole('button', { name: /^move down$/i })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: /^move up$/i }));
    expect(names()).toEqual(['Analytics', 'Cache', 'Billing']);
    expect(storedOrder()).toEqual(['p-a', 'p-c', 'p-b']);
    fireEvent.click(screen.getByRole('button', { name: /^move up$/i }));
    expect(screen.getByRole('button', { name: /^move up$/i })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: /^move down$/i }));
    expect(names()).toEqual(['Analytics', 'Cache', 'Billing']);
  });

  it('turns Move up / Move down off while a column sort or a filter is on', async () => {
    mount();
    await pick('Billing');
    expect(screen.getByRole('button', { name: /^move up$/i })).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: /^server/i }));
    expect(screen.getByRole('button', { name: /^move up$/i })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: /^server/i }));
    fireEvent.click(screen.getByRole('button', { name: /^server/i }));
    expect(screen.getByRole('button', { name: /^move up$/i })).toBeEnabled();
    fireEvent.change(screen.getByPlaceholderText(/filter connections/i), { target: { value: 'b' } });
    expect(screen.getByRole('button', { name: /^move up$/i })).toBeDisabled();
  });

  it('drops a connection between rows, before the row it lands on', async () => {
    mount();
    await screen.findByTestId('connection-table');
    drag(screen.getByTestId('connection-row-p-c'), screen.getByTestId('connection-row-p-a'));
    expect(names()).toEqual(['Cache', 'Analytics', 'Billing']);
    expect(storedOrder()).toEqual(['p-c', 'p-a', 'p-b']);
  });

  it('shows an insertion line on the row a connection would land on', async () => {
    mount();
    await screen.findByTestId('connection-table');
    fireEvent.dragStart(screen.getByTestId('connection-row-p-c'));
    fireEvent.dragOver(screen.getByTestId('connection-row-p-a'));
    expect(screen.getByTestId('connection-row-p-a')).toHaveAttribute('data-drop-position', 'before');
    fireEvent.dragEnd(screen.getByTestId('connection-row-p-c'));
    expect(screen.getByTestId('connection-row-p-a')).not.toHaveAttribute('data-drop-position');
  });

  it('drops a connection on a row in another folder: it takes that folder and that place', async () => {
    localStorage.setItem('mqlens_folders', JSON.stringify([{ id: 'f-1', name: 'One', parentId: null }]));
    localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-a': 'f-1', 'p-b': 'f-1' }));
    mount();
    fireEvent.click(await within(await screen.findByTestId('connection-table')).findByText('One'));
    drag(screen.getByTestId('connection-row-p-c'), screen.getByTestId('connection-row-p-b'));
    await waitFor(() => expect(storedMap()['p-c']).toBe('f-1'));
    expect(names()).toEqual(['Analytics', 'Cache', 'Billing']);
  });

  it('reorders folders by dragging a folder onto another, and from the folder menu', async () => {
    localStorage.setItem('mqlens_folders', JSON.stringify([
      { id: 'f-1', name: 'One', parentId: null },
      { id: 'f-2', name: 'Two', parentId: null },
    ]));
    mount();
    await within(await screen.findByTestId('connection-table')).findByText('Two');
    drag(screen.getByTestId('folder-row-f-2'), screen.getByTestId('folder-row-f-1'));
    expect(storedFolderIds()).toEqual(['f-2', 'f-1']);
    // A folder dropped on a folder never moves a connection.
    expect(storedMap()).toEqual({});
    fireEvent.contextMenu(screen.getByText('Two'));
    fireEvent.click(await screen.findByRole('menuitem', { name: /move folder down/i }));
    expect(storedFolderIds()).toEqual(['f-1', 'f-2']);
  });

  it('turns the folder menu moves off while a column sort or a search is on', async () => {
    localStorage.setItem('mqlens_folders', JSON.stringify([
      { id: 'f-1', name: 'One', parentId: null },
      { id: 'f-2', name: 'Two', parentId: null },
    ]));
    localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-b': 'f-2' }));
    mount();
    await within(await screen.findByTestId('connection-table')).findByText('Two');
    const moveUp = async () => {
      fireEvent.contextMenu(screen.getByText('Two'));
      return screen.findByRole('menuitem', { name: /move folder up/i });
    };
    // A search hides folder One; moving Two would swap it with a hidden folder.
    fireEvent.change(screen.getByPlaceholderText(/filter connections/i), { target: { value: 'bill' } });
    expect(await moveUp()).toHaveAttribute('data-disabled');
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    fireEvent.change(screen.getByPlaceholderText(/filter connections/i), { target: { value: '' } });
    fireEvent.click(screen.getByRole('button', { name: /^server/i }));
    expect(await moveUp()).toHaveAttribute('data-disabled');
    fireEvent.click(await moveUp());
    expect(storedFolderIds()).toEqual(['f-1', 'f-2']);
  });

  it('keeps a connection’s rank when the editor moves it to another folder', async () => {
    localStorage.setItem('mqlens_folders', JSON.stringify([{ id: 'f-1', name: 'One', parentId: null }]));
    localStorage.setItem('mqlens_connection_order', JSON.stringify(['p-c', 'p-b', 'p-a']));
    mount();
    await pick('Cache');
    fireEvent.click(screen.getByRole('button', { name: /^edit$/i }));
    fireEvent.click(await screen.findByLabelText(/^folder$/i));
    fireEvent.click(await screen.findByRole('option', { name: 'One' }));
    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));
    await waitFor(() => expect(storedMap()['p-c']).toBe('f-1'));
    expect(storedOrder()).toEqual(['p-c', 'p-b', 'p-a']);
  });

  it('does not move other connections when a never-reordered user adds one', async () => {
    mount();
    await screen.findByTestId('connection-table');
    fireEvent.click(screen.getByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.change(await screen.findByLabelText(/display name/i), { target: { value: 'Aardvark' } });
    fireEvent.click(screen.getByRole('button', { name: /^save$/i }));
    await waitFor(() => expect(names()).toEqual(['Aardvark', 'Analytics', 'Billing', 'Cache']));
    expect(storedOrder()).toBeNull();
  });

  it('exports in the custom order', async () => {
    localStorage.setItem('mqlens_connection_order', JSON.stringify(['p-c', 'p-b', 'p-a']));
    mount();
    await screen.findByTestId('connection-table');
    fireEvent.click(screen.getByTestId('export-all-uris-btn'));
    const text = (await screen.findByTestId('export-uri-preview')).textContent ?? '';
    expect(JSON.parse(text).connections.map((c: any) => c.name)).toEqual(['Cache', 'Billing', 'Analytics']);
  });

  const twoFolders = () => {
    localStorage.setItem('mqlens_folders', JSON.stringify([
      { id: 'f-1', name: 'One', parentId: null },
      { id: 'f-2', name: 'Two', parentId: null },
    ]));
  };
  // jsdom lays nothing out; give a row a box so a drop can land on its bottom half.
  const withBox = (el: Element) => {
    vi.spyOn(el, 'getBoundingClientRect').mockReturnValue({ top: 0, height: 20, bottom: 20, left: 0, right: 100, width: 100, x: 0, y: 0, toJSON: () => ({}) } as DOMRect);
    return el;
  };

  it('draws the line under an open folder’s last row when a folder would land after it', async () => {
    twoFolders();
    localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-a': 'f-1', 'p-b': 'f-1' }));
    mount();
    fireEvent.click(await within(await screen.findByTestId('connection-table')).findByText('One'));
    const one = withBox(screen.getByTestId('folder-row-f-1'));
    fireEvent.dragStart(screen.getByTestId('folder-row-f-2'));
    fireEvent.dragOver(one, { clientY: 18 });
    expect(screen.getByTestId('connection-row-p-b')).toHaveAttribute('data-folder-drop-below', 'true');
    expect(screen.getByTestId('connection-row-p-a')).not.toHaveAttribute('data-folder-drop-below');
    fireEvent.drop(one, { clientY: 18 });
    expect(storedFolderIds()).toEqual(['f-1', 'f-2']);
  });

  it('clears the line when a dragged folder moves on to a place it cannot land', async () => {
    twoFolders();
    mount();
    await within(await screen.findByTestId('connection-table')).findByText('Two');
    fireEvent.dragStart(screen.getByTestId('folder-row-f-2'));
    fireEvent.dragOver(screen.getByTestId('folder-row-f-1'));
    expect(screen.getByTestId('folder-row-f-1')).toHaveAttribute('data-drop-position', 'before');
    fireEvent.dragOver(screen.getByTestId('connection-row-p-a'));
    expect(screen.getByTestId('folder-row-f-1')).not.toHaveAttribute('data-drop-position');
    // Nor over its own header.
    fireEvent.dragOver(screen.getByTestId('folder-row-f-2'));
    expect(screen.getByTestId('folder-row-f-2')).not.toHaveAttribute('data-drop-position');
  });

  it('moves a connection dropped on an empty folder’s placeholder into that folder', async () => {
    twoFolders();
    mount();
    fireEvent.click(await within(await screen.findByTestId('connection-table')).findByText('Two'));
    drag(screen.getByTestId('connection-row-p-c'), screen.getByTestId('folder-empty-f-2'));
    await waitFor(() => expect(storedMap()['p-c']).toBe('f-2'));
  });

  it('turns Move up / Move down off while the folder filter hides the picked connection', async () => {
    twoFolders();
    localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-a': 'f-1', 'p-b': 'f-1' }));
    mount();
    fireEvent.click(await within(await screen.findByTestId('connection-table')).findByText('One'));
    await pick('Billing');
    expect(screen.getByRole('button', { name: /^move up$/i })).toBeEnabled();
    fireEvent.click(screen.getByTestId('folder-filter-select'));
    fireEvent.click(await screen.findByRole('option', { name: 'Two' }));
    expect(screen.getByRole('button', { name: /^move up$/i })).toBeDisabled();
  });

  it('lists a connection whose folder is gone under the Root filter, as the table shows it', async () => {
    twoFolders();
    localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-c': 'f-deleted' }));
    mount();
    await screen.findByTestId('connection-table');
    expect(names()).toContain('Cache');
    fireEvent.click(screen.getByTestId('folder-filter-select'));
    fireEvent.click(await screen.findByRole('option', { name: /root|no folder/i }));
    expect(names()).toEqual(['Analytics', 'Billing', 'Cache']);
  });

  it('keeps the custom order through an export and an import into empty storage', async () => {
    localStorage.setItem('mqlens_folders', JSON.stringify([{ id: 'f-1', name: 'One', parentId: null }]));
    localStorage.setItem('mqlens_profile_folders', JSON.stringify({ 'p-a': 'f-1', 'p-c': 'f-1' }));
    localStorage.setItem('mqlens_connection_order', JSON.stringify(['p-c', 'p-b', 'p-a']));
    const first = mount();
    await screen.findByTestId('connection-table');
    fireEvent.click(screen.getByTestId('export-all-uris-btn'));
    const exported = (await screen.findByTestId('export-uri-preview')).textContent ?? '';
    first.unmount();

    localStorage.clear();
    list = [];
    mockOpenDialog.mockResolvedValue('/tmp/connections.json');
    mockReadTextFile.mockResolvedValue(exported);
    mount();
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(await screen.findByTestId('enter-manually'));
    fireEvent.pointerDown(screen.getByTestId('import-uri-btn'), { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByTestId('import-from-file'));
    fireEvent.click(await screen.findByRole('button', { name: /import all/i }));
    await waitFor(() => expect(within(screen.getByTestId('connection-table')).getAllByTestId('connection-row-name').map(el => el.textContent)).toEqual(['Cache', 'Analytics', 'Billing']));
  });
});

describe('the folded editor tabs (#368)', () => {
  beforeEach(() => mockInvoke.mockReset());

  const tab = (name: string) => screen.queryByRole('button', { name });
  const toggle = () => screen.getByRole('button', { name: 'Advanced' });
  const open = async (profile?: object, action: 'Edit' | 'Duplicate' = 'Edit') => {
    mockInvoke.mockImplementation((cmd: string) =>
      cmd === 'load_connection_profiles' ? Promise.resolve(profile ? [{ id: 'p1', name: 'Saved', ...profile }] : []) : Promise.resolve(null));
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    if (!profile) {
      fireEvent.click(await screen.findByRole('button', { name: 'New...' }));
      return void fireEvent.click(screen.getByTestId('enter-manually'));
    }
    fireEvent.click((await screen.findAllByText('Saved'))[0]);
    fireEvent.click(screen.getByRole('button', { name: action }));
  };
  const ssh = { enabled: true, host: 'bastion', port: 22, user: 'ops', auth: { type: 'agent' } };

  it('shows Server and Authentication, and the rest once Advanced is open', async () => {
    await open();
    expect(tab('Server')).toBeInTheDocument();
    expect(tab('Authentication')).toBeInTheDocument();
    expect(toggle()).toHaveAttribute('aria-expanded', 'false');
    const folded = ['TLS / SSL', 'SSH Tunnel', 'Proxy', 'Driver Options'];
    for (const name of folded) expect(tab(name)).toBeNull();
    // A blank form's own defaults are not settings anyone made.
    expect(screen.queryByTestId('advanced-in-use')).toBeNull();

    fireEvent.click(toggle());
    expect(toggle()).toHaveAttribute('aria-expanded', 'true');
    for (const name of folded) expect(tab(name)).not.toHaveAttribute('title');
  });

  it('goes back to Server when it is folded with one of its tabs showing', async () => {
    await open();
    fireEvent.click(toggle());
    fireEvent.click(tab('Proxy')!);
    fireEvent.click(toggle());
    expect(tab('Proxy')).toBeNull();
    expect(tab('Server')).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByTestId('host-list')).toBeInTheDocument();
  });

  it.each([
    ['TLS / SSL', { uri: 'mongodb://h:27017/?tls=true' }],
    ['TLS / SSL', { uri: 'mongodb+srv://h.example/?tls=false' }],
    ['TLS / SSL', { uri: 'mongodb+srv://h.example/?tlsCertificateKeyFile=%2Fc.pem' }],
    ['SSH Tunnel', { uri: 'mongodb://h:27017', ssh }],
    ['Proxy', { uri: 'mongodb://h:27017/?proxyHost=p.example' }],
  ])('opens unfolded on a profile that uses %s (%j), and still names it when folded', async (name, profile) => {
    await open(profile);
    expect(tab(name)).toHaveAttribute('title', 'In use');
    expect(screen.queryByTestId('advanced-in-use')).toBeNull();
    fireEvent.click(toggle());
    expect(screen.getByTestId('advanced-in-use')).toHaveTextContent(name);
  });

  it('stays folded for driver options alone, and names them', async () => {
    await open({ uri: 'mongodb+srv://h.example/?retryWrites=true&w=majority' });
    expect(toggle()).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByTestId('advanced-in-use')).toHaveTextContent(/^Driver Options$/);
  });

  it.each([
    'mongodb://h:27017',
    'mongodb://h:27017/?tls=false',
    'mongodb+srv://h.example/?tls=true',
    'mongodb://h:27017?appName=MQLens&connectTimeoutMS=10000&serverSelectionTimeoutMS=30000',
  ])('marks nothing on %s', async (uri) => {
    await open({ uri });
    expect(toggle()).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByTestId('advanced-in-use')).toBeNull();
  });

  it('folds again when a connection string is imported next', async () => {
    await open({ uri: 'mongodb://h:27017/?tls=true' });
    expect(tab('TLS / SSL')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    vi.stubGlobal('navigator', Object.create(navigator, { clipboard: { value: { readText: async () => 'mongodb://h2:27017' } } }));
    fireEvent.pointerDown(await screen.findByTestId('import-uri-toolbar-btn'), { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByTestId('import-from-clipboard'));
    expect(await screen.findByRole('button', { name: 'Advanced' })).toHaveAttribute('aria-expanded', 'false');
    vi.unstubAllGlobals();
  });

  it('unfolds on a copy of a profile too, and folds again for a new connection', async () => {
    await open({ uri: 'mongodb://h:27017/?tls=true' }, 'Duplicate');
    expect(tab('TLS / SSL')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    fireEvent.click(await screen.findByRole('button', { name: 'New...' }));
    fireEvent.click(screen.getByTestId('enter-manually'));
    expect(tab('TLS / SSL')).toBeNull();
  });

  it.each([['mongodb://h:27017/?tls=true', 'true'], ['mongodb://h:27017', 'false']])('carries %s from the paste screen with Advanced expanded: %s', async (uri, expanded) => {
    mockInvoke.mockImplementation((cmd: string) => Promise.resolve(cmd === 'load_connection_profiles' ? [] : null));
    render(<ConnectionManager isOpen={true} onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: 'New...' }));
    fireEvent.change(screen.getByLabelText('Connection URI'), { target: { value: uri } });
    fireEvent.click(screen.getByTestId('enter-manually'));
    expect(toggle()).toHaveAttribute('aria-expanded', expanded);
  });
});

describe('adding a connection from its connection string (#365)', () => {
  const calls: { cmd: string; args: any }[] = [];

  beforeEach(() => {
    localStorage.clear();
    calls.length = 0;
    mockInvoke.mockReset();
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_connection_profiles')
        return Promise.resolve([{ id: 'p-1', name: 'Saved', uri: 'mongodb://saved.example:27017' }]);
      if (cmd === 'connect_db') return Promise.resolve('conn-1');
      return Promise.resolve(null);
    });
  });

  const openNew = async () => {
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    return screen.getByLabelText('Connection URI');
  };
  const paste = (value: string) =>
    fireEvent.change(screen.getByLabelText('Connection URI'), { target: { value } });

  it('opens on the connection string alone, ready to paste into', async () => {
    expect(await openNew()).toHaveFocus();
    expect(screen.getByLabelText('Connection URI')).toHaveValue('');
    expect(screen.queryByRole('button', { name: 'Authentication' })).toBeNull();
    expect(screen.queryByTestId('host-list')).toBeNull();
    expect(screen.getByTestId('editor-connect-btn')).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Test Connection' })).toBeDisabled();
    expect(screen.queryByTestId('uri-understood')).toBeNull();
  });

  it('shows what it read, without the password', async () => {
    await openNew();
    paste('mongodb://bob:hunter2@a.example:27017,b.example:27018/shop?replicaSet=rs0&authMechanism=SCRAM-SHA-1');
    const read = screen.getByTestId('uri-understood');
    expect(read).toHaveTextContent('Replica Set');
    expect(read).toHaveTextContent('a.example:27017, b.example:27018');
    expect(read).toHaveTextContent('SCRAM-SHA-1');
    expect(read).toHaveTextContent('Authentication Database');
    expect(read).toHaveTextContent('shop');
    expect(read).not.toHaveTextContent('hunter2');
  });

  it('names a login that leaves the mechanism to the server as just that', async () => {
    await openNew();
    paste('mongodb+srv://bob:hunter2@cluster0.example.net');
    const read = screen.getByTestId('uri-understood');
    expect(read).toHaveTextContent('Username and password');
    expect(read).not.toHaveTextContent('SCRAM');
    expect(read).toHaveTextContent(/mongodb\+srv/);
  });

  it('leaves out the authentication database when nobody signs in', async () => {
    await openNew();
    paste('mongodb://localhost:27017');
    expect(screen.getByTestId('uri-understood')).not.toHaveTextContent('Authentication Database');
  });

  it('connects on exactly the string that was pasted', async () => {
    await openNew();
    paste('mongodb://trial/?retryWrites=false&zlibCompressionLevel=3');
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await waitFor(() => expect(calls.find((c) => c.cmd === 'connect_db')?.args.uri).toBe('mongodb://trial/?retryWrites=false&zlibCompressionLevel=3'));
  });

  it('connects on Enter', async () => {
    const field = await openNew();
    fireEvent.keyDown(field, { key: 'Enter' });
    expect(calls.some((c) => c.cmd === 'connect_db')).toBe(false);
    paste('mongodb://trial:27017');
    fireEvent.keyDown(field, { key: 'Enter' });
    await waitFor(() => expect(calls.some((c) => c.cmd === 'connect_db')).toBe(true));
  });

  it('takes the connection string out of a pasted command', async () => {
    await openNew();
    paste('mongosh "mongodb://trial:27017/shop"');
    expect(screen.getByLabelText('Connection URI')).toHaveValue('mongodb://trial:27017/shop');
  });

  it('takes it out of an environment assignment, whatever the variable is called', async () => {
    await openNew();
    paste('MONGODB_URI="mongodb+srv://cluster.example.net/shop"');
    expect(screen.getByLabelText('Connection URI')).toHaveValue('mongodb+srv://cluster.example.net/shop');
  });

  it('says so when the text is not a connection string', async () => {
    await openNew();
    paste('trial:27017');
    expect(screen.getByTestId('uri-not-understood')).toBeInTheDocument();
    expect(screen.getByTestId('editor-connect-btn')).toBeDisabled();
  });

  it('keeps taking keystrokes after the password is typed, and hides it on leaving', async () => {
    const field = await openNew();
    fireEvent.focus(field);
    paste('mongodb://bob:hunter2@');
    expect(field).not.toHaveAttribute('readonly');
    expect(field).toHaveValue('mongodb://bob:hunter2@');
    fireEvent.blur(field);
    expect((field as HTMLInputElement).value).not.toContain('hunter2');
  });

  it('survives a half-typed escape', async () => {
    await openNew();
    paste('mongodb://bob:p%4@trial');
    expect(screen.getByTestId('uri-not-understood')).toBeInTheDocument();
  });

  it('carries the string into the form when entering details by hand', async () => {
    await openNew();
    paste('mongodb://a.example:27018');
    fireEvent.click(screen.getByRole('button', { name: 'Enter details manually' }));
    expect(screen.getByTestId('host-list')).toHaveValue('a.example:27018');
    expect(screen.getByRole('button', { name: 'Authentication' })).toBeInTheDocument();
  });

  it('opens the blank form when there is no string to carry', async () => {
    await openNew();
    fireEvent.click(screen.getByRole('button', { name: 'Enter details manually' }));
    expect(screen.getByTestId('host-list')).toHaveValue('localhost:27017');
  });

  it('still opens a saved connection on the form', async () => {
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /^edit/i }));
    expect(screen.getByTestId('host-list')).toHaveValue('saved.example:27017');
  });
});

describe('offering a MongoDB that is already running here (#367)', () => {
  const LOCAL = {
    uri: 'mongodb://127.0.0.1:27017/?directConnection=true',
    host: '127.0.0.1:27017',
    version: '8.0.4',
    kind: 'replicaSet',
    needs_login: false,
  };
  let profiles: any[] = [];
  let probe: () => Promise<any> = () => Promise.resolve(LOCAL);
  const calls: { cmd: string; args: any }[] = [];
  const asked = (cmd: string) => calls.filter((c) => c.cmd === cmd);

  beforeEach(() => {
    localStorage.clear();
    calls.length = 0;
    profiles = [];
    probe = () => Promise.resolve(LOCAL);
    mockInvoke.mockReset();
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      calls.push({ cmd, args });
      if (cmd === 'load_connection_profiles') return Promise.resolve(profiles);
      if (cmd === 'find_local_mongodb') return probe();
      if (cmd === 'connect_db') return Promise.resolve('conn-local');
      return Promise.resolve(null);
    });
  });

  const manager = (isOpen = true) => <ConnectionManager isOpen={isOpen} onClose={() => {}} onConnect={() => {}} />;

  it('says what answered, on the empty list', async () => {
    render(manager());
    const offer = await screen.findByTestId('local-server');
    expect(offer).toHaveTextContent('127.0.0.1:27017');
    expect(offer).toHaveTextContent('8.0.4');
    expect(offer).toHaveTextContent('Replica Set');
  });

  it('connects in one click and then offers to save', async () => {
    render(manager());
    fireEvent.click(within(await screen.findByTestId('local-server')).getByRole('button', { name: 'Connect' }));
    await screen.findByTestId('connect-save-offer');
    expect(asked('connect_db')[0].args.uri).toBe('mongodb://127.0.0.1:27017?directConnection=true');
  });

  it('is offered in the new connection dialog too, and keeps the name typed there', async () => {
    render(manager());
    await screen.findByTestId('local-server');
    fireEvent.click(screen.getByRole('button', { name: /new\.\.\./i }));
    fireEvent.change(screen.getByLabelText('Display Name'), { target: { value: 'My laptop' } });
    // One offer, in the dialog: the list's own is behind it.
    fireEvent.click(within(screen.getByTestId('local-server')).getByRole('button', { name: 'Connect' }));
    await screen.findByTestId('connect-save-offer');
    expect(screen.getByLabelText('Display Name')).toHaveValue('My laptop');
    expect(screen.queryByTestId('local-server')).toBeNull();
  });

  it('connects straight to it, whatever tunnel was being set up in the dialog', async () => {
    render(manager());
    await screen.findByTestId('local-server');
    fireEvent.click(screen.getByRole('button', { name: /new\.\.\./i }));
    fireEvent.click(screen.getByTestId('enter-manually'));
    fireEvent.click(foldedTab('SSH Tunnel'));
    fireEvent.click(document.getElementById('ssh-enable')!);
    fireEvent.change(screen.getByPlaceholderText('ssh.server.com'), { target: { value: 'bastion.example' } });
    fireEvent.click(within(screen.getByTestId('local-server')).getByRole('button', { name: 'Connect' }));
    await screen.findByTestId('connect-save-offer');
    expect(asked('connect_db')[0].args.ssh).toBeNull();
  });

  it('asks for the login first when the server wants one', async () => {
    probe = () => Promise.resolve({ ...LOCAL, version: null, kind: 'standalone', needs_login: true });
    render(manager());
    fireEvent.click(within(await screen.findByTestId('local-server')).getByRole('button', { name: 'Sign in…' }));
    expect(screen.getByLabelText('Username')).toHaveFocus();
    fireEvent.change(screen.getByLabelText('Username'), { target: { value: 'root' } });
    fireEvent.change(screen.getByLabelText('Password'), { target: { value: 'example' } });
    expect(asked('connect_db')).toHaveLength(0);
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await waitFor(() => expect(asked('connect_db')[0].args.uri).toContain('mongodb://root:example@127.0.0.1:27017'));
    // Which SCRAM the account has is for the driver to settle with the server.
    expect(asked('connect_db')[0].args.uri).not.toContain('authMechanism');
  });

  it('stays on the form after the offer is taken', async () => {
    probe = () => Promise.resolve({ ...LOCAL, needs_login: true });
    render(manager());
    fireEvent.click(within(await screen.findByTestId('local-server')).getByRole('button', { name: 'Sign in…' }));
    fireEvent.click(screen.getByRole('button', { name: 'Server' }));
    await pickSelectOption('topology-select', /full uri string only/i);
    expect(screen.getByTestId('topology-select')).toBeInTheDocument();
  });

  it('shows nothing when nothing answers, or the check fails', async () => {
    for (const answer of [() => Promise.resolve(null), () => Promise.reject('boom')]) {
      calls.length = 0;
      probe = answer;
      const { unmount } = render(manager());
      await waitFor(() => expect(asked('find_local_mongodb')).toHaveLength(1));
      await act(async () => {});
      expect(screen.queryByTestId('local-server')).toBeNull();
      expect(screen.queryByText(/boom/)).toBeNull();
      unmount();
    }
  });

  it('does not look when there are saved connections', async () => {
    profiles = [{ id: 'p-1', name: 'Saved', uri: 'mongodb://saved.example:27017' }];
    render(manager());
    await screen.findAllByText('Saved');
    expect(asked('find_local_mongodb')).toHaveLength(0);
  });

  it('looks once, however often the manager is opened', async () => {
    const { rerender } = render(manager());
    await screen.findByTestId('local-server');
    rerender(<DialogProvider>{manager(false)}</DialogProvider>);
    rerender(<DialogProvider>{manager()}</DialogProvider>);
    await waitFor(() => expect(asked('load_connection_profiles')).toHaveLength(2));
    await screen.findByTestId('local-server');
    expect(asked('find_local_mongodb')).toHaveLength(1);
  });
});

describe('fixing a failed connection from its error (#366)', () => {
  const UNTRUSTED = 'Server selection timeout: invalid peer certificate: UnknownIssuer';
  let connectUris: string[] = [];
  let failure = '';

  beforeEach(() => {
    localStorage.clear();
    connectUris = [];
    mockInvoke.mockReset();
    mockOpenDialog.mockReset();
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'load_connection_profiles') return Promise.resolve([]);
      if (cmd === 'connect_db' || cmd === 'test_connection_uri') {
        connectUris.push(args.uri);
        return Promise.reject(failure);
      }
      return Promise.reject(new Error(`Unhandled mock: ${cmd}`));
    });
  });

  const failWith = async (error: string, uri = 'mongodb://trial:27017', button = 'editor-connect-btn', pasted = false) => {
    failure = error;
    render(<ConnectionManager isOpen onClose={() => {}} onConnect={() => {}} />);
    fireEvent.click(await screen.findByRole('button', { name: /new\.\.\./i }));
    if (!pasted) {
      fireEvent.click(await screen.findByTestId('enter-manually'));
      await pickSelectOption('topology-select', /full uri string only/i);
    }
    fireEvent.change(screen.getByLabelText(/connection uri/i), { target: { value: uri } });
    fireEvent.click(button === 'editor-connect-btn' ? screen.getByTestId(button) : screen.getByRole('button', { name: button }));
    await screen.findByTestId(button === 'editor-connect-btn' ? 'connect-error-summary' : 'test-result-summary');
  };
  const reconnect = async () => {
    fireEvent.click(screen.getByTestId('editor-connect-btn'));
    await waitFor(() => expect(connectUris).toHaveLength(2));
    return connectUris[1];
  };

  it('takes a refused sign-in to the password, and names the auth database', async () => {
    await failWith('Authentication failed.', 'mongodb://bob:wrong@trial:27017/shop');
    expect(screen.getByTestId('connect-error')).toHaveTextContent('Authentication Database: shop');
    fireEvent.click(screen.getByRole('button', { name: 'Edit credentials' }));
    expect(screen.getByLabelText('Password')).toHaveFocus();
    expect(screen.getByLabelText('Password')).toHaveValue('wrong');
    expect(screen.getByLabelText('Authentication Database')).toHaveValue('shop');
  });

  it.each(['Edit credentials', 'Enable TLS'])('leaves the pasted string for the form on "%s", and stays there', async (fix) => {
    await failWith(fix === 'Enable TLS' ? 'unexpected end of file' : 'Authentication failed.', 'mongodb://bob:wrong@trial:27017', undefined, true);
    fireEvent.click(screen.getByRole('button', { name: fix }));
    fireEvent.click(screen.getByRole('button', { name: 'Server' }));
    await pickSelectOption('topology-select', /full uri string only/i);
    expect(screen.getByTestId('topology-select')).toBeInTheDocument();
  });

  it('takes a pasted string back to its field for "Edit server"', async () => {
    await failWith('Connection refused (os error 61)', 'mongodb://trial:27017', undefined, true);
    fireEvent.click(screen.getByRole('button', { name: 'Edit server' }));
    expect(screen.getByLabelText('Connection URI')).toHaveFocus();
  });

  it('takes a refused certificate sign-in, which has no password, to the user', async () => {
    await failWith('Authentication failed.', 'mongodb://trial:27017/?authMechanism=MONGODB-X509&tls=true');
    expect(screen.getByTestId('connect-error')).not.toHaveTextContent('Authentication Database');
    fireEvent.click(screen.getByRole('button', { name: 'Edit credentials' }));
    expect(document.getElementById('auth-user')).toHaveFocus();
  });

  it.each([
    ['Connection refused (os error 61)'],
    ['failed to lookup address information'],
    ['Server selection timeout: No available servers'],
  ])('takes "%s" back to the server address', async (error) => {
    await failWith(error);
    fireEvent.click(foldedTab('TLS / SSL'));
    fireEvent.click(screen.getByRole('button', { name: 'Edit server' }));
    expect(screen.getByLabelText(/connection uri/i)).toHaveFocus();
  });

  it('focuses the first host when the form holds the address', async () => {
    await failWith('Connection refused (os error 61)', 'mongodb://a:27017,b:27017');
    fireEvent.click(screen.getByTestId('parse-uri-btn'));
    fireEvent.click(screen.getByRole('button', { name: 'Edit server' }));
    expect(screen.getByTestId('member-host-0')).toHaveFocus();
  });

  it('turns TLS on for a server that hung up', async () => {
    await failWith('unexpected end of file');
    fireEvent.click(screen.getByRole('button', { name: 'Enable TLS' }));
    expect(screen.queryByTestId('connect-error')).toBeNull();
    expect(screen.getByLabelText('Use TLS/SSL to connect')).toBeChecked();
    expect(await reconnect()).toContain('tls=true');
  });

  it.each(['mongodb://trial:27017/?tls=true', 'mongodb+srv://cluster.example.net'])(
    'does not offer TLS to %s, which already uses it',
    async (uri) => {
      await failWith('unexpected end of file', uri);
      expect(screen.queryByRole('button', { name: 'Enable TLS' })).toBeNull();
    },
  );

  it('reads an IPv6 address typed into the host list', () => {
    expect(textToHosts('[::1]:27018, [fe80::1], db.example:27017')).toEqual([
      { host: '[::1]', port: '27018' },
      { host: '[fe80::1]', port: '' },
      { host: 'db.example', port: '27017' },
    ]);
  });

  it('keeps an IPv6 address', async () => {
    await failWith('unexpected end of file', 'mongodb://[::1]:27018,[fe80::1]');
    fireEvent.click(screen.getByRole('button', { name: 'Enable TLS' }));
    expect(await reconnect()).toBe('mongodb://[::1]:27018,[fe80::1]:27017?tls=true');
  });

  it('leaves the sign-in method to the driver when the URI did', async () => {
    await failWith(UNTRUSTED, 'mongodb://bob:pw@trial:27017/?tls=true');
    fireEvent.click(screen.getByRole('button', { name: 'Allow invalid certificates' }));
    expect(await reconnect()).toBe('mongodb://bob:pw@trial:27017?tls=true&tlsAllowInvalidCertificates=true');
  });

  it('names the sign-in method once one is chosen', async () => {
    await failWith('Authentication failed.', 'mongodb://bob:pw@trial:27017');
    fireEvent.click(screen.getByRole('button', { name: 'Edit credentials' }));
    await pickSelectOption('auth-method-select', /^scram-sha-1$/i);
    await pickSelectOption('auth-method-select', /scram-sha-256/i);
    expect(await reconnect()).toContain('authMechanism=SCRAM-SHA-256');
  });

  it('picks a CA file for an untrusted certificate', async () => {
    mockOpenDialog.mockResolvedValue('/certs/ca.pem');
    await failWith(UNTRUSTED, 'mongodb://trial:27017/?tls=true');
    fireEvent.click(screen.getByRole('button', { name: 'Use a CA file…' }));
    await waitFor(() => expect(screen.queryByTestId('connect-error')).toBeNull());
    const uri = await reconnect();
    expect(uri).toContain('mongodb://trial:27017');
    expect(uri).toContain('tlsCAFile=%2Fcerts%2Fca.pem');
  });

  it('changes nothing when the CA picker is cancelled', async () => {
    mockOpenDialog.mockResolvedValue(null);
    await failWith(UNTRUSTED, 'mongodb://trial:27017/?tls=true');
    fireEvent.click(screen.getByRole('button', { name: 'Use a CA file…' }));
    await waitFor(() => expect(mockOpenDialog).toHaveBeenCalled());
    expect(screen.getByTestId('connect-error')).toBeInTheDocument();
    expect(await reconnect()).toBe('mongodb://trial:27017/?tls=true');
  });

  it('warns before allowing invalid certificates, then allows them', async () => {
    await failWith(UNTRUSTED, 'mongodb+srv://cluster.example.net');
    expect(screen.getByTestId('connect-error')).toHaveTextContent(/man-in-the-middle/);
    fireEvent.click(screen.getByRole('button', { name: 'Allow invalid certificates' }));
    expect(screen.getByLabelText(/allow invalid certificates/i)).toBeChecked();
    expect(screen.getByLabelText(/allow invalid certificates/i)).toBeEnabled();
    expect(await reconnect()).toContain('tlsAllowInvalidCertificates=true');
  });

  it('offers the same fixes on a failed connection test', async () => {
    await failWith('unexpected end of file', undefined, 'Test Connection');
    fireEvent.click(screen.getByRole('button', { name: 'Enable TLS' }));
    expect(screen.queryByTestId('test-result-summary')).toBeNull();
    expect(screen.getByLabelText('Use TLS/SSL to connect')).toBeChecked();
  });

  it('survives a half-typed escape in the URI while the error is showing', async () => {
    await failWith('Authentication failed.', 'mongodb://bob:wrong@trial:27017');
    fireEvent.focus(screen.getByLabelText(/connection uri/i));
    fireEvent.change(screen.getByLabelText(/connection uri/i), { target: { value: 'mongodb://bob:p%4@trial:27017' } });
    expect(screen.getByRole('button', { name: 'Edit credentials' })).toBeInTheDocument();
  });

  it('offers no fix for an error it does not recognise', async () => {
    await failWith('Unsupported SCRAM exchange');
    expect(screen.queryByTestId('connection-fixes')).toBeNull();
  });
});
