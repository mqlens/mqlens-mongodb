import { describe, it, expect, vi, beforeEach } from 'vitest';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...a: unknown[]) => invokeMock(...a) }));

import { loadWriteHistory, planRestore, readDocument, recordWriteHistory } from '../writeHistory';

beforeEach(() => {
  invokeMock.mockReset();
});

describe('recordWriteHistory', () => {
  it('records the entry against its collection, stamped with the time', async () => {
    invokeMock.mockResolvedValue(undefined);
    await recordWriteHistory('Local', 'shop', 'orders', { op: 'delete', id: '1', doc: '{"_id":1}' });
    const [cmd, args] = invokeMock.mock.calls[0];
    expect(cmd).toBe('record_write_history');
    expect(args).toMatchObject({
      connectionName: 'Local',
      db: 'shop',
      collection: 'orders',
      entry: { op: 'delete', id: '1', doc: '{"_id":1}' },
    });
    expect(Number.isNaN(Date.parse(args.entry.at))).toBe(false);
  });

  // The URI is the only other key, and it can carry credentials (#615).
  it('keeps nothing for a connection with no name', async () => {
    await recordWriteHistory('', 'shop', 'orders', { op: 'delete', id: '1', doc: '{"_id":1}' });
    expect(invokeMock).not.toHaveBeenCalled();
  });

  // A write has already landed: losing its history entry must not fail it.
  it('never throws', async () => {
    invokeMock.mockImplementation(() => Promise.reject(new Error('disk full')));
    await expect(recordWriteHistory('Local', 'shop', 'orders', { op: 'edit', id: '1', doc: '{}' })).resolves.toBeUndefined();
  });
});

describe('loadWriteHistory', () => {
  it('loads one collection', async () => {
    invokeMock.mockResolvedValue([]);
    await loadWriteHistory('Local', 'shop', 'orders');
    expect(invokeMock).toHaveBeenCalledWith('load_write_history', { connectionName: 'Local', db: 'shop', collection: 'orders' });
  });
});

describe('readDocument', () => {
  it('reads the whole document by _id, whatever the tab shows', async () => {
    invokeMock.mockResolvedValue('{"_id":{"$oid":"64b000000000000000000001"},"a":1}');
    const doc = await readDocument({ connectionId: 'c1', db: 'shop', collection: 'orders' }, { $oid: '64b000000000000000000001' });
    expect(doc).toBe('{"_id":{"$oid":"64b000000000000000000001"},"a":1}');
    // Its own command, not the grid's find, so it never takes the place of a
    // refresh in anything that waits on one.
    expect(invokeMock).toHaveBeenCalledWith('read_document', {
      id: 'c1',
      database: 'shop',
      collection: 'orders',
      filter: '{"_id":{"$oid":"64b000000000000000000001"}}',
    });
  });

  it('is null for a document that is not there', async () => {
    invokeMock.mockResolvedValue(null);
    expect(await readDocument({ connectionId: 'c1', db: 'shop', collection: 'orders' }, 1)).toBeNull();
  });

  // A failed read is not a missing document: History must not offer to insert it.
  it('rejects when the read fails', async () => {
    invokeMock.mockImplementation(() => Promise.reject(new Error('timeout')));
    await expect(readDocument({ connectionId: 'c1', db: 'shop', collection: 'orders' }, 1)).rejects.toThrow('timeout');
  });
});

describe('planRestore', () => {
  it('re-inserts a document that is gone', () => {
    expect(planRestore('{"_id":1,"a":1}', null)).toEqual({ kind: 'insert', document: '{"_id":1,"a":1}' });
  });

  it('writes the stored version over the current one, only while the current one is still there', () => {
    const plan = planRestore('{"_id":1,"a":1}', '{"_id":1,"a":2,"b":3}');
    expect(plan.kind).toBe('update');
    if (plan.kind !== 'update') return;
    expect(JSON.parse(plan.original)).toEqual({ _id: 1, a: 2, b: 3 });
    expect(JSON.parse(plan.edited)).toEqual({ _id: 1, a: 1 });
    // Changed and removed fields must still hold what the diff showed.
    expect(plan.condition).toEqual({
      a: { $eq: 2, $not: { $type: 'array' } },
      b: { $eq: 3, $not: { $type: 'array' } },
    });
  });

  it('has nothing to do when the document already matches', () => {
    expect(planRestore('{"_id":1,"a":1}', '{"_id":1,"a":1}')).toEqual({ kind: 'same' });
  });

  // A field put back by an earlier restore comes last: the same fields in
  // another order are still the same document, with nothing to write.
  it('has nothing to do when the document holds the same fields in another order', () => {
    expect(planRestore('{"_id":1,"a":1,"b":2}', '{"_id":1,"b":2,"a":1}')).toEqual({ kind: 'same' });
  });

  // As with Undo: a change a filter cannot guard is not written.
  it('refuses a change it cannot guard', () => {
    expect(planRestore('{"_id":1,"a":1}', '{"_id":1,"a.b":2}')).toEqual({ kind: 'unguarded' });
  });
  // The update writes a sub-document the current one lacks whole, so a field
  // another client put under it since the diff was shown would be lost: the
  // write applies only while the sub-document is still missing (#618 review).
  it('writes a sub-document back only while it is still missing', () => {
    const plan = planRestore('{"_id":1,"profile":{"name":"Ada"}}', '{"_id":1}');
    expect(plan.kind).toBe('update');
    if (plan.kind !== 'update') return;
    expect(plan.condition).toEqual({ profile: { $exists: false } });
  });

  it('writes a nested sub-document back only while it is still missing', () => {
    const plan = planRestore('{"_id":1,"a":{"x":1,"p":{"n":1}}}', '{"_id":1,"a":{"x":1}}');
    expect(plan.kind).toBe('update');
    if (plan.kind !== 'update') return;
    expect(plan.condition).toEqual({ a: { $type: 'object', $not: { $type: 'array' } }, 'a.p': { $exists: false } });
  });

  // The backend sends an Int64 past 2^53 as $numberLong, so no digit is lost
  // on its way to the write.
  // A whole Double reads as 2.0, which the backend parses back as a Double.
  // Through JavaScript it would be 2, and written as an Int32 (#618 review).
  it('keeps a whole Double a Double', () => {
    const plan = planRestore('{"_id":1,"n":2.0,"in":{"m":[1.0]}}', '{"_id":1,"n":3,"in":{"m":[4]}}');
    expect(plan.kind).toBe('update');
    if (plan.kind !== 'update') return;
    expect(plan.edited).toContain('"n":2.0');
    expect(plan.edited).toContain('[1.0]');
  });

  // read_document writes canonical Extended JSON, so a whole Double and an
  // integer stay apart: the backend writes that field, and the guard checks
  // it (#618 review).
  it('guards a field whose only difference is its numeric type', () => {
    const plan = planRestore(
      '{"_id":1,"n":{"$numberDouble":"2.0"},"a":{"$numberInt":"1"}}',
      '{"_id":1,"n":{"$numberInt":"2"},"a":{"$numberInt":"2"}}'
    );
    expect(plan.kind).toBe('update');
    if (plan.kind !== 'update') return;
    expect(plan.condition).toEqual({
      n: { $eq: { $numberInt: '2' }, $not: { $type: 'array' }, $type: 'int' },
      a: { $eq: { $numberInt: '2' }, $not: { $type: 'array' }, $type: 'int' },
    });
  });

  // $eq finds 2 and 2.0 equal, so a number's guard also holds its type: a
  // change to the type alone since the diff was shown is a change too
  // (#618 review). Fields of sub-documents are guarded by path, so theirs too.
  it("guards each number's type as well as its value", () => {
    const plan = planRestore(
      '{"_id":1,"l":{"$numberLong":"1"},"d":{"$numberDouble":"1.5"},"s":{"x":{"$numberDecimal":"1"}}}',
      '{"_id":1,"l":{"$numberLong":"2"},"d":{"$numberDouble":"2.5"},"s":{"x":{"$numberDecimal":"2"}}}'
    );
    expect(plan.kind).toBe('update');
    if (plan.kind !== 'update') return;
    expect(plan.condition).toMatchObject({ l: { $type: 'long' }, d: { $type: 'double' }, 's.x': { $type: 'decimal' } });
  });

  it('is not the same when only a numeric type differs', () => {
    expect(planRestore('{"_id":1,"n":{"$numberDouble":"2.0"}}', '{"_id":1,"n":{"$numberInt":"2"}}').kind).toBe('update');
  });

  it('keeps every digit of a large Int64', () => {
    const plan = planRestore(
      '{"_id":1,"n":{"$numberLong":"9007199254740993"}}',
      '{"_id":1,"n":{"$numberLong":"9007199254740995"}}'
    );
    expect(plan.kind).toBe('update');
    if (plan.kind !== 'update') return;
    expect(plan.edited).toContain('9007199254740993');
  });
});
