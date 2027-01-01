import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import { renderWithProviders } from '../../test/render-with-providers';
import { DialogProvider } from '../dialogs/DialogProvider';
import { TransactionView } from '../TransactionView';
import { keepTransactionDrafts } from '../../lib/transactionDrafts';

const mockInvoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => mockInvoke(...args) }));

let outcome: () => Promise<unknown>;
const show = (mode: 'normal' | 'confirm_destructive' = 'normal') =>
  renderWithProviders(
    <DialogProvider>
      <TransactionView tabId="t1" connectionId="c1" databaseName="shop" connectionMode={mode} />
    </DialogProvider>,
  );
const op = (n: number) => screen.getByTestId(`transaction-op-${n}`);
const set = (n: number, label: string, value: string) => {
  const field = [...op(n).querySelectorAll<HTMLInputElement>('input, textarea, select')].find((el) => el.getAttribute('aria-label') === label);
  fireEvent.change(field!, { target: { value } });
};
const add = () => fireEvent.click(screen.getByRole('button', { name: 'Add operation' }));
const runs = () => mockInvoke.mock.calls.filter(([cmd]) => cmd === 'run_transaction').map(([, args]) => args);

/** One insert, then one delete. */
function queueTwo() {
  add();
  set(0, 'Collection', 'orders');
  set(0, 'Document', "{ _id: ObjectId('603d779f4f102e3a105c3120') }");
  add();
  set(1, 'Operation', 'delete');
  set(1, 'Collection', 'carts');
  set(1, 'Filter', '{ user: 1 }');
}
const QUEUED = [
  { type: 'insert', database: 'shop', collection: 'orders', document: '{"_id":{"$oid":"603d779f4f102e3a105c3120"}}' },
  { type: 'delete', database: 'shop', collection: 'carts', filter: '{"user":1}', many: false },
];

describe('TransactionView (#213)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    keepTransactionDrafts([]);
    outcome = async () => ({ committed: false, results: [{ matched: 1, changed: 1 }, { matched: 0, changed: 0 }], failed: null });
    mockInvoke.mockImplementation((cmd: string) =>
      cmd === 'list_collections' ? Promise.resolve([{ name: 'orders', type: 'collection' }]) : cmd === 'run_transaction' ? outcome() : Promise.reject(new Error(cmd)));
  });

  it('runs nothing until every operation is filled in', () => {
    show();
    expect(screen.getByRole('button', { name: 'Test' })).toBeDisabled();
    add();
    expect(screen.getByRole('button', { name: 'Commit' })).toBeDisabled();
    set(0, 'Collection', 'orders');
    set(0, 'Document', '{}');
    expect(screen.getByRole('button', { name: 'Commit' })).toBeEnabled();
  });

  it('tests the queue in one call and says what each operation would do', async () => {
    show();
    queueTwo();
    fireEvent.click(screen.getByRole('button', { name: 'Test' }));
    expect(await screen.findByRole('status')).toHaveTextContent('Nothing was changed');
    expect(runs()).toEqual([{ id: 'c1', ops: QUEUED, commit: false, confirmed: false }]);
    expect(op(0)).toHaveTextContent('1 matched, 1 changed');
    expect(op(1)).toHaveTextContent('0 matched, 0 changed');
    // A result belongs to the queue that gave it.
    set(1, 'Filter', '{ user: 2 }');
    expect(op(0)).not.toHaveTextContent('matched');
  });

  it('marks the operation that failed and says everything was rolled back', async () => {
    outcome = async () => ({ committed: false, results: [{ matched: 1, changed: 1 }], failed: { index: 1, error: 'boom' } });
    show();
    queueTwo();
    fireEvent.click(screen.getByRole('button', { name: 'Commit' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Operation 2 failed, so everything was rolled back');
    expect(op(1)).toHaveTextContent('boom');
  });

  it('empties the queue once it is committed, so it cannot be committed twice', async () => {
    outcome = async () => ({ committed: true, results: [{ matched: 1, changed: 1 }, { matched: 1, changed: 1 }], failed: null });
    show();
    queueTwo();
    fireEvent.click(screen.getByRole('button', { name: 'Commit' }));
    expect(await screen.findByRole('status')).toHaveTextContent('Committed 2 operations');
    expect(screen.queryByTestId('transaction-op-0')).toBeNull();
  });

  it('asks before committing a write to many documents, and by name on a safeguarded connection', async () => {
    show('confirm_destructive');
    queueTwo();
    fireEvent.click(screen.getByLabelText('All matching documents'));
    fireEvent.click(screen.getByRole('button', { name: 'Commit' }));
    const typed = await screen.findByTestId('dialog-input');
    expect(runs()).toEqual([]);
    fireEvent.change(typed, { target: { value: 'shop' } });
    expect(screen.getByTestId('dialog-confirm')).toHaveTextContent('Commit');
    fireEvent.click(screen.getByTestId('dialog-confirm'));
    await waitFor(() => expect(runs()).toEqual([expect.objectContaining({ commit: true, confirmed: true, ops: [QUEUED[0], { ...QUEUED[1], many: true }] })]));
  });

  it('keeps the queue when the call itself fails, and names an operation that cannot be read', async () => {
    outcome = () => Promise.reject('Transactions need a replica set');
    show();
    queueTwo();
    fireEvent.click(screen.getByRole('button', { name: 'Test' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Transactions need a replica set');
    set(1, 'Filter', '{ user: ');
    fireEvent.click(screen.getByRole('button', { name: 'Test' }));
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('Operation 2'));
    expect(runs()).toHaveLength(1);
  });

  // An empty filter matches every document, so text that says nothing must not become one.
  it.each([';', '// { user: 1 }', '/* { user: 1 } */', '/* a */ // { b }\n', 'user /* { */', '5', 'null'])('does not take %s as a filter', async (filter) => {
    show();
    queueTwo();
    set(1, 'Filter', filter);
    fireEvent.click(screen.getByRole('button', { name: 'Commit' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Operation 2');
    expect(runs()).toEqual([]);
  });

  // Strict JSON goes as typed, like the document editor sends it, so 1.0 stays a double.
  it.each([
    ['{"n": 1.0, "big": 12345678901234567890}', '{"n": 1.0, "big": 12345678901234567890}'],
    ['{"n": Long("5"), "d": NumberDecimal("1.10")}', '{"n": {"$numberLong":"5"}, "d": {"$numberDecimal":"1.10"}}'],
    ['{ at: ISODate("2026-01-02T03:04:05Z"), n: Long("5"), d: NumberDecimal("1.10"), big: 1234567890123456789 }',
      '{"at":{"$date":{"$numberLong":"1767323045000"}},"n":{"$numberLong":"5"},"d":{"$numberDecimal":"1.10"},"big":{"$numberLong":"1234567890123456789"}}'],
  ])('keeps the number types of %s', async (typed, sent) => {
    show();
    add();
    set(0, 'Collection', 'orders');
    set(0, 'Document', typed);
    fireEvent.click(screen.getByRole('button', { name: 'Test' }));
    await waitFor(() => expect(runs()).toHaveLength(1));
    expect(runs()[0].ops[0].document).toBe(sent);
  });

  it('takes a filter with a comment before it', async () => {
    show();
    queueTwo();
    set(1, 'Filter', '/* one */ // two\n { user: 1 }');
    fireEvent.click(screen.getByRole('button', { name: 'Test' }));
    await waitFor(() => expect(runs()).toEqual([expect.objectContaining({ ops: QUEUED })]));
  });

  // Tabs out of sight are unmounted, and moving one to another pane mounts it again.
  it('keeps the queue while its tab is unmounted', () => {
    const { unmount } = show();
    queueTwo();
    unmount();
    show();
    expect(op(1)).toHaveTextContent('Filter');
    expect(screen.getByDisplayValue('{ user: 1 }')).toBeInTheDocument();
  });

  it('empties the queue when a commit finishes while its tab is unmounted', async () => {
    let finish = (_: unknown) => {};
    outcome = () => new Promise((resolve) => (finish = resolve));
    const { unmount } = show();
    queueTwo();
    fireEvent.click(screen.getByRole('button', { name: 'Commit' }));
    await waitFor(() => expect(runs()).toHaveLength(1));
    unmount();
    show();
    expect(screen.getByRole('button', { name: 'Commit' })).toBeDisabled();
    await act(async () => finish({ committed: true, results: [{ matched: 1, changed: 1 }, { matched: 1, changed: 1 }], failed: null }));
    expect(screen.getByRole('status')).toHaveTextContent('Committed 2 operations');
    expect(screen.queryByTestId('transaction-op-0')).toBeNull();
  });

  it('names the collections a commit writes many documents in, and does nothing when it is refused', async () => {
    show();
    queueTwo();
    set(1, 'Database', 'archive');
    fireEvent.click(screen.getByLabelText('All matching documents'));
    fireEvent.click(screen.getByRole('button', { name: 'Commit' }));
    expect(await screen.findByRole('dialog')).toHaveTextContent('archive.carts');
    fireEvent.click(screen.getByTestId('dialog-cancel'));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(runs()).toEqual([]);
  });

  it('removes an operation', () => {
    show();
    queueTwo();
    fireEvent.click(screen.getAllByRole('button', { name: 'Remove operation' })[0]);
    expect(screen.queryByTestId('transaction-op-1')).toBeNull();
    expect(op(0)).toHaveTextContent('Filter');
  });
});
