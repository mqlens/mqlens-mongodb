import { describe, it, expect, vi, beforeEach } from 'vitest';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...a: unknown[]) => invokeMock(...a) }));

import { loadShellHistory, recallStep, recordShellHistory, NO_RECALL } from '../shellHistory';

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
  ])('never records %s', async (_name, text) => {
    await recordShellHistory('Local', `print("before")\n${text}`, 'admin');
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('records a URI that carries no credentials', async () => {
    await recordShellHistory('Local', 'connect("mongodb://db.example.com:27017/admin")', 'admin');
    expect(invokeMock).toHaveBeenCalledTimes(1);
  });

  it('keeps nothing for a connection with no name', async () => {
    await recordShellHistory('', 'db', 'test');
    expect(invokeMock).not.toHaveBeenCalled();
  });
});
