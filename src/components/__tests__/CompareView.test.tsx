import { useState } from 'react';
import { Binary, Double, Int32, serialize } from 'bson';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import { renderWithProviders } from '../../test/render-with-providers';
import { DialogProvider } from '../dialogs/DialogProvider';
import type { ExportTaskInfo } from '../TaskManager';
import { CompareView } from '../CompareView';

const mockInvoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => mockInvoke(...args) }));

const COUNTS = { added: 1, changed: 2, removed: 3, identical: 40, truncated: false };
let counts = COUNTS;
let finish: (patch: Partial<ExportTaskInfo>) => void;
const task = (id: string, kind: string): ExportTaskInfo => ({ id, kind, label: '', status: 'running', processed: 5, total: 10, message: 'Comparing documents', createdAtMs: 0 });

function Host({ mode }: { mode: 'normal' | 'confirm_destructive' }) {
  const [tasks, setTasks] = useState<ExportTaskInfo[]>([]);
  finish = (patch) => setTasks((all) => all.map((one, i) => (i === all.length - 1 ? { ...one, ...patch } : one)));
  return (
    <DialogProvider>
      <CompareView
        connectionId="c1"
        database="shop"
        collection="orders"
        connections={[{ id: 'c1', name: 'Live', mode: 'normal' }, { id: 'c2', name: 'Copy', mode }]}
        tasks={tasks}
        onTaskStarted={(one) => setTasks((all) => [...all, one])}
        onCancel={onCancel}
        trackSync={(_, start) => start()}
      />
    </DialogProvider>
  );
}
const onCancel = vi.fn();
const calls = (cmd: string) => mockInvoke.mock.calls.filter(([name]) => name === cmd).map(([, args]) => args);
const button = (name: string | RegExp) => screen.getByRole('button', { name });

async function compared(mode: 'normal' | 'confirm_destructive' = 'normal') {
  renderWithProviders(<Host mode={mode} />);
  fireEvent.click(button('Compare'));
  await screen.findByRole('progressbar');
  act(() => finish({ status: 'completed' }));
  await screen.findByText('40 identical');
}

describe('CompareView (#212)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    counts = COUNTS;
    mockInvoke.mockImplementation(async (cmd: string, args: Record<string, unknown>) => {
      if (cmd === 'list_databases') return ['shop'];
      if (cmd === 'list_collections') return [{ name: 'orders', type: 'collection' }];
      if (cmd === 'start_compare') return task('cmp', 'compare');
      if (cmd === 'start_sync') return task('sync', 'sync');
      if (cmd === 'get_comparison') return { counts, rows: [{ key: `"${args.kind}-1"`, sourceId: args.kind === 'removed' ? null : '1', targetId: args.kind === 'added' ? null : '2' }] };
      if (cmd === 'read_document') return new Binary(serialize({ _id: 1, meta: { $numberLong: '7', other: args.id === 'c1' ? 1 : 2 }, type: args.id === 'c1' ? new Int32(1) : new Double(1), same: 'x' })).toString('base64');
      throw new Error(cmd);
    });
  });

  it('compares with the same collection on another connection, by _id, unless told otherwise', async () => {
    renderWithProviders(<Host mode="normal" />);
    fireEvent.change(screen.getByLabelText('Match by'), { target: { value: 'sku' } });
    fireEvent.change(screen.getByLabelText('Filter'), { target: { value: '{ on: true }' } });
    fireEvent.change(screen.getByLabelText('Ignore fields'), { target: { value: 'updatedAt, meta.by ,' } });
    fireEvent.click(button('Compare'));
    await waitFor(() => expect(calls('start_compare')).toEqual([{
      request: {
        source: { id: 'c1', database: 'shop', collection: 'orders' },
        target: { id: 'c2', database: 'shop', collection: 'orders' },
        key: 'sku', filter: '{"on":true}', ignore: ['updatedAt', 'meta.by'],
      },
    }]));
    fireEvent.click(await screen.findByRole('button', { name: 'Cancel' }));
    expect(onCancel).toHaveBeenCalledWith('cmp');
    act(() => finish({ status: 'failed', error: 'no single value' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('no single value');
  });

  it('shows each kind of difference, and a document from both sides', async () => {
    await compared();
    expect(screen.getByRole('tab', { name: '2 changed' })).toHaveAttribute('aria-selected', 'true');
    fireEvent.click(await screen.findByRole('button', { name: '"changed-1"' }));
    await screen.findByRole('dialog');
    expect(calls('read_document')).toEqual([
      { id: 'c1', database: 'shop', collection: 'orders', filter: '{"_id":1}', asBson: true },
      { id: 'c2', database: 'shop', collection: 'orders', filter: '{"_id":2}', asBson: true },
    ]);
    // Fields that imitate Extended JSON are shown, not read as a number.
    expect(screen.getByTestId('diff-left')).toHaveTextContent('"other" : NumberInt(1)');
    expect(screen.getByTestId('diff-right')).toHaveTextContent('"other" : NumberInt(2)');
    // The number's type is a difference to the comparison, so it is one here.
    expect(screen.getByTestId('diff-summary')).toHaveTextContent('2 changed');
    fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' });
    fireEvent.click(screen.getByRole('tab', { name: '3 removed' }));
    expect(await screen.findByRole('button', { name: '"removed-1"' })).toBeInTheDocument();
  });

  it('names documents the way the rest of the app writes values', async () => {
    const answer = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd: string, args: unknown) => (cmd === 'get_comparison'
      ? { counts, rows: [{ key: '{"$numberInt":"7"}', sourceId: '1', targetId: '1' }, { key: '{"$oid":"6b327f4aa67313c8b3c1c408"}', sourceId: '2', targetId: '2' }] }
      : answer(cmd, args)));
    await compared();
    expect(await screen.findByRole('button', { name: 'NumberInt(7)' })).toBeInTheDocument();
    expect(button('ObjectId("6b327f4aa67313c8b3c1c408")')).toBeInTheDocument();
  });

  it('drops a comparison whose target was changed while it was starting', async () => {
    let started = () => {};
    const answer = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd: string, args: unknown) => {
      if (cmd === 'start_compare') await new Promise<void>((resolve) => (started = resolve));
      return answer(cmd, args);
    });
    renderWithProviders(<Host mode="normal" />);
    fireEvent.click(button('Compare'));
    await waitFor(() => expect(calls('start_compare')).toHaveLength(1));
    fireEvent.change(screen.getByLabelText('Collection'), { target: { value: 'archive' } });
    await act(async () => started());
    act(() => finish({ status: 'completed' }));
    await act(async () => {});
    // Syncing it would write to orders while the confirmation named archive.
    expect(screen.queryByRole('button', { name: 'Sync…' })).toBeNull();
    expect(calls('get_comparison')).toEqual([]);
  });

  it('drops a page that arrives after another kind was chosen, or twice', async () => {
    counts = { ...COUNTS, changed: 450 };
    const waiting: (() => void)[] = [];
    const answer = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd: string, args: Record<string, number>) => {
      if (cmd !== 'get_comparison') return answer(cmd, args);
      if (args.skip > 0) await new Promise<void>((resolve) => waiting.push(resolve));
      const rows = Array.from({ length: args.limit }, (_, i) => ({ key: `"${args.kind}-${args.skip + i}"`, sourceId: '1', targetId: '2' }));
      return { counts, rows };
    });
    await compared();
    const arrive = () => act(async () => waiting.splice(0).forEach((resolve) => resolve()));
    fireEvent.click(await screen.findByRole('button', { name: 'Show more' }));
    fireEvent.click(button('Show more'));
    await arrive();
    const { limit } = calls('get_comparison')[0];
    expect(screen.getAllByRole('button', { name: /^"changed-/ })).toHaveLength(2 * limit);

    fireEvent.click(button('Show more'));
    fireEvent.click(screen.getByRole('tab', { name: '3 removed' }));
    await screen.findByRole('button', { name: '"removed-0"' });
    await arrive();
    expect(screen.queryByRole('button', { name: /^"changed-/ })).toBeNull();
  });

  it('syncs without deleting unless asked, and says what it did', async () => {
    await compared();
    expect(screen.getByLabelText(/^Delete/)).not.toBeChecked();
    fireEvent.click(button('Sync…'));
    expect(await screen.findByRole('dialog')).toHaveTextContent('Insert 1, update 2 and delete 0 documents in shop.orders on Copy');
    expect(calls('start_sync')).toEqual([]);
    fireEvent.click(screen.getByTestId('dialog-confirm'));
    await waitFor(() => expect(calls('start_sync')).toEqual([{ taskId: 'cmp', choice: { insert: true, update: true, delete: false }, confirmed: false }]));
    act(() => finish({ status: 'completed', message: 'Inserted 1, updated 1', summary: { failed: [{ collection: '7', error: 'E11000' }] } as never }));
    expect(await screen.findByRole('status')).toHaveTextContent('Inserted 1, updated 1');
    expect(screen.getByRole('status')).toHaveTextContent('E11000');
    // The comparison was used up.
    expect(screen.queryByRole('button', { name: 'Sync…' })).toBeNull();
  });

  it('says that new documents are inserted with their ignored fields', async () => {
    renderWithProviders(<Host mode="normal" />);
    fireEvent.change(screen.getByLabelText('Ignore fields'), { target: { value: 'secret' } });
    fireEvent.click(button('Compare'));
    await screen.findByRole('progressbar');
    act(() => finish({ status: 'completed' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Sync…' }));
    expect(await screen.findByRole('dialog')).toHaveTextContent('New documents are inserted whole, including ignored fields (secret).');
  });

  it.each(['normal', 'confirm_destructive'] as const)('deletes only after the collection name is typed (%s)', async (mode) => {
    await compared(mode);
    fireEvent.click(screen.getByLabelText(/^Delete/));
    fireEvent.click(button('Sync…'));
    fireEvent.change(await screen.findByTestId('dialog-input'), { target: { value: 'orders' } });
    expect(screen.getByTestId('dialog-confirm')).toHaveTextContent('Sync');
    fireEvent.click(screen.getByTestId('dialog-confirm'));
    await waitFor(() => expect(calls('start_sync')).toEqual([{ taskId: 'cmp', choice: { insert: true, update: true, delete: true }, confirmed: true }]));
  });

  it('asks for the name before updating a safeguarded connection', async () => {
    await compared('confirm_destructive');
    fireEvent.click(button('Sync…'));
    expect(await screen.findByTestId('dialog-input')).toBeInTheDocument();
  });

  it('drops a result when the comparison is edited, and says when differences were left out', async () => {
    counts = { ...COUNTS, truncated: true };
    await compared();
    expect(screen.getByText(/Only the first/)).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('Match by'), { target: { value: 'sku' } });
    expect(screen.queryByText('40 identical')).toBeNull();
  });
});
