import { describe, it, expect, vi, beforeEach } from 'vitest';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...a: unknown[]) => invokeMock(...a) }));

import { loadShellHistory, recallStep, recordShellHistory, remapRecall, NO_RECALL } from '../shellHistory';

describe('recallStep', () => {
  const history = ['newest', 'older', 'oldest'];

  it('walks back through history on Up, keeping the draft', () => {
    const first = recallStep(NO_RECALL, 'up', history, 'my draft')!;
    expect(first).toMatchObject({ index: 0, shown: 'newest', draft: 'my draft' });
    const second = recallStep(first, 'up', history, 'newest')!;
    expect(second).toMatchObject({ index: 1, shown: 'older', draft: 'my draft' });
  });

  it('stops at the oldest entry', () => {
    const oldest = { index: 2, shown: 'oldest', draft: '' };
    expect(recallStep(oldest, 'up', history, 'oldest')).toBeNull();
  });

  it('walks forward on Down and gives the draft back past the newest', () => {
    const older = { index: 1, shown: 'older', draft: 'my draft' };
    const newest = recallStep(older, 'down', history, 'older')!;
    expect(newest).toMatchObject({ index: 0, shown: 'newest' });
    expect(recallStep(newest, 'down', history, 'newest')).toEqual({ index: -1, shown: 'my draft', draft: 'my draft' });
  });

  it('does nothing on Down when not recalling', () => {
    expect(recallStep(NO_RECALL, 'down', history, 'text')).toBeNull();
  });

  it('starts over from the edited text once a recalled entry is changed', () => {
    const older = { index: 1, shown: 'older', draft: 'my draft' };
    expect(recallStep(older, 'up', history, 'older, edited')).toMatchObject({
      index: 0,
      shown: 'newest',
      draft: 'older, edited',
    });
    expect(recallStep(older, 'down', history, 'older, edited')).toBeNull();
  });

  it('has nothing to recall from an empty history', () => {
    expect(recallStep(NO_RECALL, 'up', [], 'text')).toBeNull();
  });
});

// Another shell can record while this one is recalling (#615 review).
describe('remapRecall', () => {
  it('follows the shown entry to its place in a refreshed list, keeping the draft', () => {
    const recall = { index: 0, shown: 'newest', draft: 'my draft' };
    expect(remapRecall(recall, ['other shell', 'newest', 'older'])).toEqual({ ...recall, index: 1 });
  });

  it("matches the editor's CRLF text to the stored LF text", () => {
    const recall = { index: 0, shown: 'a\r\nb', draft: '' };
    expect(remapRecall(recall, ['x', 'a\nb']).index).toBe(1);
  });

  it('stops recalling when the shown entry is gone', () => {
    expect(remapRecall({ index: 0, shown: 'gone', draft: 'd' }, ['x'])).toEqual(NO_RECALL);
  });

  it('leaves a shell that is not recalling alone', () => {
    expect(remapRecall(NO_RECALL, ['x'])).toBe(NO_RECALL);
  });
});

describe('shellHistory', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
  });

  it('records a run with its database and time, under the connection name', async () => {
    await recordShellHistory('Local', 'db.orders.find({})', 'shop');
    const [cmd, args] = invokeMock.mock.calls[0];
    expect(cmd).toBe('record_shell_history');
    expect(args.connectionName).toBe('Local');
    expect(args.entry).toMatchObject({ text: 'db.orders.find({})', db: 'shop' });
    expect(Number.isNaN(Date.parse(args.entry.ranAt))).toBe(false);
  });

  it('loads a connection\'s history', async () => {
    invokeMock.mockResolvedValue([{ text: 'db', db: 'test', ranAt: 't' }]);
    expect(await loadShellHistory('Local')).toEqual([{ text: 'db', db: 'test', ranAt: 't' }]);
    expect(invokeMock).toHaveBeenCalledWith('load_shell_history', { connectionName: 'Local' });
  });

  // mongosh itself leaves these out of its history file.
  it.each([
    ['db.auth', 'db.auth("admin", "s3cret")'],
    ['db.auth with a prompt', 'db.auth("admin", passwordPrompt())'],
    ['createUser across lines', 'db.createUser({\n  user: "app",\n  pwd: "s3cret",\n  roles: []\n})'],
    ['updateUser', 'db.updateUser("app", { pwd: "n3w" })'],
    ['changeUserPassword', 'db.changeUserPassword("app", "n3w")'],
    ['createUser by runCommand', 'db.runCommand({ createUser: "app", pwd: "x", roles: [] })'],
    ['a pwd key on its own', 'const p = { pwd: "x" }'],
    ['mixed case', 'DB.CREATEUSER({ user: "a" })'],
    ['a URI with credentials', 'connect("mongodb://admin:s3cret@db.example.com:27017/admin")'],
    ['an SRV URI with credentials', 'new Mongo("mongodb+srv://admin:s3cret@cluster0.example.net")'],
    // #615 review: quotes inside the password, and credentials as separate arguments.
    ['a URI password with an apostrophe', `connect("mongodb://admin:pa'ss@localhost:27017/admin")`],
    ['a URI password with a double quote', "const uri = 'mongodb://admin:pa\"ss@localhost/admin'"],
    ['a URI password with a space', 'const uri = "mongodb://admin:my pass@localhost/admin"'],
    ['connect with separate credentials', 'connect("mongodb://host/admin", "admin", "s3cret")'],
    ['new Mongo, then a login', 'const m = new Mongo("host"); m.getDB("admin")'],
  ])('never records %s', async (_name, text) => {
    await recordShellHistory('Local', `print("before")\n${text}`, 'admin');
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('records a URI that carries no credentials', async () => {
    await recordShellHistory('Local', 'const uri = "mongodb://db.example.com:27017/admin"', 'admin');
    expect(invokeMock).toHaveBeenCalledTimes(1);
  });

  it('keeps nothing for a connection with no name', async () => {
    await recordShellHistory('', 'db', 'test');
    expect(invokeMock).not.toHaveBeenCalled();
  });
});
