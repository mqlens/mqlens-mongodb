import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, render, screen, fireEvent, waitFor, within } from '@testing-library/react';
import { MongoShell } from '../MongoShell';
import {
  readShellSession,
  renameShellSession,
  resetShellSessions,
  writeShellSession,
} from '../../lib/mongoshSession';
import { TabVisibleContext } from '../../workspace/tabVisibility';
import { resetResultsFindShortcutForTests } from '../../lib/resultsFindShortcut';
import { createFakeMonaco } from '../../test/fakeMonaco';
import { echoValues } from '../../lib/shellStatement';

const mockInvoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: any[]) => mockInvoke(...args),
}));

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
const mockOpenUrl = vi.fn();
vi.mock('@tauri-apps/plugin-opener', () => ({
  openUrl: (...args: any[]) => mockOpenUrl(...args),
}));

// The shell hands the library only `defaultValue` (useMonacoValue writes later
// values into the model itself), so show whichever one the editor was given.
let lastEditorProps: Record<string, unknown> | undefined;
vi.mock('@monaco-editor/react', () => ({
  default: (props: any) => {
    lastEditorProps = props;
    const { value, defaultValue, onChange } = props;
    return (
      <textarea
        aria-label="mongosh editor"
        value={value ?? defaultValue}
        onChange={(event) => onChange(event.target.value)}
      />
    );
  },
}));

describe('MongoShell Component', () => {
  it('labels Run with Shift+Enter, and its tooltip names Ctrl+Enter for the statement at the cursor', async () => {
    render(
      <MongoShell connectionId="conn-1" connectionName="mock" connectionUri="mongodb://prod-replica-set" databaseName="sales_db" />,
    );
    const run = await screen.findByTestId('shell-run');
    expect(screen.getByTestId('shell-run-hint')).toHaveTextContent('Shift ↵');
    expect(run).toHaveAttribute('title', expect.stringContaining('Shift ↵'));
    expect(run).toHaveAttribute('title', expect.stringContaining('Ctrl ↵'));
  });

  describe('script files', () => {
    const renderShell = async () => {
      render(
        <MongoShell connectionId="conn-1" connectionName="mock" connectionUri="mongodb://prod-replica-set" databaseName="sales_db" />,
      );
      await screen.findByText(/mongosh session attached/);
      return screen.getByLabelText('mongosh editor') as HTMLTextAreaElement;
    };

    it('opens a script file into the editor', async () => {
      mockOpenDialog.mockResolvedValue('/scripts/report.js');
      mockReadTextFile.mockResolvedValue('db.orders.find()\nprint("done")');
      const editor = await renderShell();

      fireEvent.click(screen.getByTestId('shell-open-script'));

      await waitFor(() => expect(editor.value).toBe('db.orders.find()\nprint("done")'));
      expect(mockReadTextFile).toHaveBeenCalledWith('/scripts/report.js');
    });

    it('saves the editor to the file chosen, offering the last path again', async () => {
      mockOpenDialog.mockResolvedValue('/scripts/report.js');
      mockReadTextFile.mockResolvedValue('print(1)');
      mockSaveDialog.mockResolvedValue('/scripts/report.js');
      mockWriteTextFile.mockResolvedValue(undefined);
      const editor = await renderShell();
      fireEvent.click(screen.getByTestId('shell-open-script'));
      await waitFor(() => expect(editor.value).toBe('print(1)'));

      fireEvent.change(editor, { target: { value: 'print(2)' } });
      fireEvent.click(screen.getByTestId('shell-save-script'));

      await waitFor(() => expect(mockWriteTextFile).toHaveBeenCalledWith('/scripts/report.js', 'print(2)'));
      expect(mockSaveDialog).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: '/scripts/report.js' }));
    });

    it('still offers the opened file after the shell remounts', async () => {
      mockOpenDialog.mockResolvedValue('/scripts/report.js');
      mockReadTextFile.mockResolvedValue('print(1)');
      mockSaveDialog.mockResolvedValue(null);
      const shellTab = () => (
        <MongoShell
          connectionId="conn-1"
          connectionName="mock"
          connectionUri="mongodb://prod-replica-set"
          databaseName="sales_db"
          sessionKey="tab-shell-script"
        />
      );
      const { unmount } = render(shellTab());
      await screen.findByText(/mongosh session attached/);
      fireEvent.click(screen.getByTestId('shell-open-script'));
      await waitFor(() => expect(mockReadTextFile).toHaveBeenCalled());
      await waitFor(() => expect(readShellSession('tab-shell-script')).toBeDefined());
      unmount();

      render(shellTab());
      fireEvent.click(await screen.findByTestId('shell-save-script'));
      await waitFor(() =>
        expect(mockSaveDialog).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: '/scripts/report.js' }))
      );
    });

    it('keeps the edited script with its path across a remount, so Save writes it back', async () => {
      mockOpenDialog.mockResolvedValue('/scripts/report.js');
      mockReadTextFile.mockResolvedValue('print(1)');
      mockSaveDialog.mockResolvedValue('/scripts/report.js');
      mockWriteTextFile.mockResolvedValue(undefined);
      const shellTab = () => (
        <MongoShell
          connectionId="conn-1"
          connectionName="mock"
          connectionUri="mongodb://prod-replica-set"
          databaseName="sales_db"
          sessionKey="tab-shell-script-text"
        />
      );
      const { unmount } = render(shellTab());
      await screen.findByText(/mongosh session attached/);
      fireEvent.click(screen.getByTestId('shell-open-script'));
      const editor = screen.getByLabelText('mongosh editor') as HTMLTextAreaElement;
      await waitFor(() => expect(editor.value).toBe('print(1)'));
      fireEvent.change(editor, { target: { value: 'print(2)' } });
      unmount();

      render(shellTab());
      await waitFor(() =>
        expect((screen.getByLabelText('mongosh editor') as HTMLTextAreaElement).value).toBe('print(2)')
      );
      fireEvent.click(screen.getByTestId('shell-save-script'));
      await waitFor(() => expect(mockWriteTextFile).toHaveBeenCalledWith('/scripts/report.js', 'print(2)'));
    });

    it('opens a newly requested query over the edited text, but keeps the text for the same one', async () => {
      const shellTab = (initialCommand: string) => (
        <MongoShell
          connectionId="conn-1"
          connectionName="mock"
          connectionUri="mongodb://prod-replica-set"
          databaseName="sales_db"
          collectionName="orders"
          initialCommand={initialCommand}
          sessionKey="tab-shell-reopened"
        />
      );
      const editorValue = () => (screen.getByLabelText('mongosh editor') as HTMLTextAreaElement).value;
      const first = render(shellTab('db.orders.find({a: 1})'));
      await screen.findByText(/mongosh session attached/);
      fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'print(2)' } });
      first.unmount();

      const same = render(shellTab('db.orders.find({a: 1})'));
      await waitFor(() => expect(editorValue()).toBe('print(2)'));
      same.unmount();

      render(shellTab('db.orders.find({a: 2})'));
      await waitFor(() => expect(editorValue()).toBe('db.orders.find({a: 2})'));
    });

    it('keeps the editor text in the session while the tab still owns it', async () => {
      render(
        <MongoShell
          connectionId="conn-1"
          connectionName="mock"
          connectionUri="mongodb://prod-replica-set"
          databaseName="sales_db"
          sessionKey="tab-shell-live-text"
        />
      );
      await screen.findByText(/mongosh session attached/);
      fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'print(3)' } });
      await waitFor(() => expect(readShellSession('tab-shell-live-text')?.editorText).toBe('print(3)'));
    });

    it('restores the script and its path from the backend when the cache is empty', async () => {
      const base = mockInvoke.getMockImplementation()!;
      mockInvoke.mockImplementation((cmd: string, args: any) =>
        cmd === 'claim_shell_tab_state' && args?.tabId === 'tab-shell-moved'
          ? Promise.resolve({
              sessionId: null, entries: [], currentDb: 'sales_db', autoRanCommand: true,
              aiOpen: false, aiMessages: [], scriptPath: '/scripts/moved.js', editorText: 'print("moved")',
            })
          : base(cmd, args)
      );
      mockSaveDialog.mockResolvedValue(null);
      render(
        <MongoShell
          connectionId="conn-1"
          connectionName="mock"
          connectionUri="mongodb://prod-replica-set"
          databaseName="sales_db"
          sessionKey="tab-shell-moved"
        />
      );
      await waitFor(() =>
        expect((screen.getByLabelText('mongosh editor') as HTMLTextAreaElement).value).toBe('print("moved")')
      );
      fireEvent.click(screen.getByTestId('shell-save-script'));
      await waitFor(() =>
        expect(mockSaveDialog).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: '/scripts/moved.js' }))
      );
    });

    it('writes nothing when the save dialog is cancelled', async () => {
      mockSaveDialog.mockResolvedValue(null);
      await renderShell();
      fireEvent.click(screen.getByTestId('shell-save-script'));
      await waitFor(() => expect(mockSaveDialog).toHaveBeenCalled());
      expect(mockWriteTextFile).not.toHaveBeenCalled();
    });

    it('reports a file that cannot be read in the console', async () => {
      mockOpenDialog.mockResolvedValue('/scripts/gone.js');
      mockReadTextFile.mockRejectedValue('No such file');
      await renderShell();
      fireEvent.click(screen.getByTestId('shell-open-script'));
      expect(await screen.findByText(/No such file/)).toBeInTheDocument();
    });
  });

  describe('console output can be selected, copied and searched (#357)', () => {
    const withOutput = async () => {
      render(
        <MongoShell
          connectionId="conn-1"
          connectionName="mock"
          connectionUri="mongodb://prod-replica-set"
          databaseName="sales_db"
        />,
      );
      await screen.findByText(/mongosh session attached/);
      return screen.getByTestId('shell-transcript');
    };

    it('opts the transcript back into text selection', async () => {
      // The app disables selection app-wide with `user-select: none` on body,
      // so a container that never opts back in cannot be selected at all —
      // which is why the console could be read but not copied.
      const transcript = await withOutput();
      expect(transcript.className).toContain('select-text');
    });

    it('selects the whole transcript on Ctrl+A', async () => {
      const transcript = await withOutput();
      // Pointing at the console is what tells the shared resolver which pane
      // the key is meant for; nothing in this app focuses on click.
      fireEvent.pointerDown(transcript);
      window.getSelection()?.removeAllRanges();

      const event = new KeyboardEvent('keydown', {
        key: 'a',
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      });
      transcript.dispatchEvent(event);

      expect(event.defaultPrevented).toBe(true);
      const selection = window.getSelection()!;
      expect(selection.rangeCount).toBe(1);
      expect(transcript.contains(selection.anchorNode)).toBe(true);
    });

    it('leaves Ctrl+A alone while the caret is in the editor', async () => {
      // There it means "select the command I am typing".
      await withOutput();
      const editor = screen.getByLabelText('mongosh editor');
      const event = new KeyboardEvent('keydown', {
        key: 'a',
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      });
      editor.dispatchEvent(event);
      expect(event.defaultPrevented).toBe(false);
    });

    it('finds text in the output and steps between matches', async () => {
      const transcript = await withOutput();
      fireEvent.pointerDown(transcript);

      fireEvent.keyDown(transcript, { key: 'f', ctrlKey: true });
      const input = await screen.findByTestId('results-find-input');
      fireEvent.change(input, { target: { value: 'Connecting to' } });

      // The startup banner contains it, so there is something to step to.
      expect(await screen.findByTestId('results-find-status')).toHaveTextContent(/1/);
      expect(transcript.querySelectorAll('mark').length).toBeGreaterThan(0);
    });

    it('reopens find when the caret is already in the search box', async () => {
      // The find bar is a sibling of the transcript, so registering only the
      // transcript left the caret in the search box resolving to no pane and
      // the key falling through to the browser — the one flow the find input
      // routing attribute exists for (#357 review).
      const transcript = await withOutput();
      fireEvent.pointerDown(transcript);
      fireEvent.keyDown(transcript, { key: 'f', ctrlKey: true });
      const input = await screen.findByTestId('results-find-input');

      const again = new KeyboardEvent('keydown', {
        key: 'f',
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      });
      input.dispatchEvent(again);

      expect(again.defaultPrevented).toBe(true);
      expect(screen.getByTestId('results-find-bar')).toBeInTheDocument();
    });

    it('highlights a hit on the prompt, not just on the command', async () => {
      // The entry is searched as `db> command`, so a hit on the database name
      // counted and could be stepped to while nothing was marked (#357 review).
      const transcript = await withOutput();
      fireEvent.change(screen.getByLabelText('mongosh editor'), {
        target: { value: 'db.stats()' },
      });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
      // Waiting on the output, which is unique: the command text also sits
      // in the editor, so matching on it finds two elements.
      await screen.findByText('mongosh result');

      fireEvent.pointerDown(transcript);
      fireEvent.keyDown(transcript, { key: 'f', ctrlKey: true });
      fireEvent.change(await screen.findByTestId('results-find-input'), {
        target: { value: 'sales_db' },
      });

      // The prompt carries the database name, and it is marked.
      const marks = [...transcript.querySelectorAll('mark')].map((m) => m.textContent);
      expect(marks.some((text) => text?.includes('sales_db'))).toBe(true);
    });

    it('marks the matching row even when the term straddles the prompt', async () => {
      // No single marked run can carry a match spanning the prompt and the
      // command, so the row itself is highlighted and the count never claims
      // something the transcript does not show.
      const transcript = await withOutput();
      fireEvent.change(screen.getByLabelText('mongosh editor'), {
        target: { value: 'db.stats()' },
      });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
      // Waiting on the output, which is unique: the command text also sits
      // in the editor, so matching on it finds two elements.
      await screen.findByText('mongosh result');

      fireEvent.pointerDown(transcript);
      fireEvent.keyDown(transcript, { key: 'f', ctrlKey: true });
      fireEvent.change(await screen.findByTestId('results-find-input'), {
        target: { value: 'sales_db> db.stats' },
      });

      expect(await screen.findByTestId('results-find-status')).toHaveTextContent(/1/);
      expect(transcript.querySelector('.bg-warning\\/40, .bg-warning\\/15')).not.toBeNull();
    });

    it('lets the Data Viewer answer Cmd/Ctrl+F instead of the console swallowing it', async () => {
      // The console pane must not enclose the viewer. When it did, a find from
      // inside the grid resolved to the console — which cannot open a find bar
      // while the viewer is showing — and the router stopped there rather than
      // reaching the grid's own target, so the key fell through to the browser
      // (#357 review).
      render(
        <MongoShell
          connectionId="conn-1"
          connectionName="mock"
          connectionUri="mongodb://prod-replica-set"
          databaseName="sales_db"
          collectionName="customers"
        />,
      );
      await screen.findByText(/mongosh session attached/);
      fireEvent.change(screen.getByLabelText('mongosh editor'), {
        target: { value: 'db.customers.find({}).limit(10)' },
      });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
      fireEvent.click(await screen.findByRole('tab', { name: /data viewer/i }));

      const grid = await screen.findByTestId('json-view');
      fireEvent.pointerDown(grid);
      fireEvent.keyDown(grid, { key: 'f', ctrlKey: true });

      expect(await screen.findByTestId('results-find-bar')).toBeInTheDocument();
    });
    it('keeps the active match in view when new output arrives', async () => {
      // A command finishing used to jump the transcript to the bottom, taking
      // the selected match off screen while find still pointed at it.
      const transcript = await withOutput();
      fireEvent.pointerDown(transcript);
      fireEvent.keyDown(transcript, { key: 'f', ctrlKey: true });
      fireEvent.change(await screen.findByTestId('results-find-input'), {
        target: { value: 'Connecting to' },
      });
      await screen.findByTestId('results-find-status');

      // Bottom-pinning is what would move it; record where it is asked to go.
      let pinned = 0;
      Object.defineProperty(transcript, 'scrollHeight', { configurable: true, get: () => 5000 });
      transcript.scrollTop = 0;

      fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'db.stats()' } });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
      await screen.findByText('mongosh result');

      pinned = transcript.scrollTop;
      expect(pinned).toBe(0);
    });

    it('still pins to the newest output when find has no match to hold', async () => {
      const transcript = await withOutput();
      fireEvent.pointerDown(transcript);
      fireEvent.keyDown(transcript, { key: 'f', ctrlKey: true });
      fireEvent.change(await screen.findByTestId('results-find-input'), {
        target: { value: 'nothing-here-at-all' },
      });

      Object.defineProperty(transcript, 'scrollHeight', { configurable: true, get: () => 5000 });
      transcript.scrollTop = 0;
      fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'db.stats()' } });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
      await screen.findByText('mongosh result');

      expect(transcript.scrollTop).toBe(5000);
    });

    it('keeps the stepped-to match when matching output arrives', async () => {
      // Output containing the term lengthens the match list. Resetting on that
      // length change snapped the selection back to the first match and moved
      // the user off the one they had stepped to (#357 review).
      const transcript = await withOutput();
      fireEvent.pointerDown(transcript);
      fireEvent.keyDown(transcript, { key: 'f', ctrlKey: true });
      fireEvent.change(await screen.findByTestId('results-find-input'), {
        target: { value: 'mongosh' },
      });

      const status = () => screen.getByTestId('results-find-status').textContent ?? '';
      // "2 of 5" — the first number is the match the user is on.
      const current = () => Number(status().match(/\d+/)?.[0] ?? -1);
      const total = () => Number(status().match(/(\d+)\D+(\d+)/)?.[2] ?? -1);

      fireEvent.click(screen.getByTestId('results-find-next'));
      const steppedTo = current();
      const before = total();
      expect(steppedTo).toBeGreaterThan(1);

      // A command whose output also contains the term.
      fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'db.stats()' } });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
      // The new output matches too, so the total grows.
      await waitFor(() => expect(total()).toBeGreaterThan(before));

      // ...and the user is still on the match they stepped to.
      expect(current()).toBe(steppedTo);
    });
    it('marks the right characters when lowercasing would shift them', async () => {
      // `İ`.toLowerCase() is two code units, so offsets taken from a fully
      // lowercased copy do not index the original and the wrong characters
      // were marked (#357 review).
      const transcript = await withOutput();
      fireEvent.change(screen.getByLabelText('mongosh editor'), {
        target: { value: 'İstanbul' },
      });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
      await screen.findByText('mongosh result');

      fireEvent.pointerDown(transcript);
      fireEvent.keyDown(transcript, { key: 'f', ctrlKey: true });
      fireEvent.change(await screen.findByTestId('results-find-input'), {
        target: { value: 'stan' },
      });

      // Whatever is marked is exactly what was searched for, never a run
      // shifted off by the case folding.
      for (const mark of transcript.querySelectorAll('mark')) {
        expect(mark.textContent?.toLowerCase()).toBe('stan');
      }
    });

    it('copies a prompt line as a command that would actually run', async () => {
      // The gap between prompt and command was a CSS flex gap, and copying
      // serializes the DOM, so the clipboard got sales_db>db.stats() (#357
      // review). The separator has to be a real text node.
      const transcript = await withOutput();
      fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'db.stats()' } });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
      await screen.findByText('mongosh result');

      expect(transcript.textContent).toContain('sales_db> db.stats()');
    });

    it('brings the active match back into view after a trip to the Data Viewer', async () => {
      // Leaving unmounts the console subtree; coming back builds a fresh
      // transcript scrolled to the top. Nothing the scroll effect watched
      // changed across that, and bottom-pinning stands down while a search has
      // matches, so the status named a match that was off screen (#357 review).
      render(
        <MongoShell
          connectionId="conn-1"
          connectionName="mock"
          connectionUri="mongodb://prod-replica-set"
          databaseName="sales_db"
          collectionName="customers"
        />,
      );
      await screen.findByText(/mongosh session attached/);
      fireEvent.change(screen.getByLabelText('mongosh editor'), {
        target: { value: 'db.customers.find({}).limit(10)' },
      });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
      const viewerTab = await screen.findByRole('tab', { name: /data viewer/i });

      // A recognised find switches to the viewer on its own; go back to the
      // console, which is what the search is over.
      fireEvent.click(screen.getByRole('tab', { name: /console/i }));
      const transcript = await screen.findByTestId('shell-transcript');
      fireEvent.pointerDown(transcript);
      fireEvent.keyDown(transcript, { key: 'f', ctrlKey: true });
      fireEvent.change(await screen.findByTestId('results-find-input'), {
        target: { value: 'Connecting to' },
      });
      await screen.findByTestId('results-find-status');

      const scrolled = vi.fn();
      const original = Element.prototype.scrollIntoView;
      Element.prototype.scrollIntoView = scrolled;
      try {
        fireEvent.click(viewerTab);
        fireEvent.click(screen.getByRole('tab', { name: /console/i }));
        await waitFor(() => expect(scrolled).toHaveBeenCalled());
      } finally {
        Element.prototype.scrollIntoView = original;
      }
    });

    it('reports when the output does not contain the term', async () => {
      const transcript = await withOutput();
      fireEvent.pointerDown(transcript);
      fireEvent.keyDown(transcript, { key: 'f', ctrlKey: true });
      fireEvent.change(await screen.findByTestId('results-find-input'), {
        target: { value: 'nothing-here-at-all' },
      });

      expect(transcript.querySelectorAll('mark')).toHaveLength(0);
    });
  });


  it('scrolls the transcript to the newest output when its hidden tab is shown again', async () => {
    // A kept-alive tab (#240) is display:none while another tab is on screen.
    // There scrollHeight is 0, so scrolling on new output resets the position
    // — and nothing scrolled again on reveal, leaving the user at the top of
    // the transcript instead of at the command that finished meanwhile.
    const view = (visible: boolean) => (
      <TabVisibleContext.Provider value={visible}>
        <MongoShell connectionId="conn-1" connectionName="Local" connectionUri="mongodb://localhost:27017" databaseName="sales_db" sessionKey="shell-tab" />
      </TabVisibleContext.Provider>
    );
    const { rerender } = render(view(true));
    await screen.findByTestId('shell-restart-session');
    const transcript = screen.getByTestId('shell-transcript');
    let shown = true;
    Object.defineProperty(transcript, 'scrollHeight', { configurable: true, get: () => (shown ? 500 : 0) });

    shown = false;
    rerender(view(false));
    transcript.scrollTop = 0;
    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'db.orders.countDocuments()' } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
    await screen.findByText('mongosh result');
    expect(transcript.scrollTop).toBe(0);

    shown = true;
    rerender(view(true));
    expect(transcript.scrollTop).toBe(500);
  });

  beforeEach(() => {
    resetResultsFindShortcutForTests();
    resetShellSessions();
    vi.clearAllMocks();
    // The AI Helper persists per-collection transcripts to localStorage now, so
    // without this a conversation from an earlier test seeds the next one.
    localStorage.clear();
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'get_mongodb_version') {
        return Promise.resolve('7.0.5');
      }
      if (cmd === 'load_app_settings') {
        return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
      }
      if (cmd === 'test_mongosh_path') {
        return Promise.resolve('2.1.1');
      }
      if (cmd === 'start_mongosh_session') {
        return Promise.resolve({ session_id: 'shell-session-1', stdout: [], stderr: [] });
      }
      if (cmd === 'run_mongosh_command') {
        return Promise.resolve({ stdout: ['mongosh result'], stderr: [] });
      }
      if (cmd === 'run_mongosh_script') {
        return Promise.resolve({ stdout: ['script result'], stderr: [] });
      }
      if (cmd === 'stop_mongosh_session') {
        return Promise.resolve();
      }
      // The backend returns Option<Value>; unknown tabs are null, not [].
      if (cmd === 'get_shell_tab_state') {
        return Promise.resolve(null);
      }
      if (cmd === 'set_shell_tab_state' || cmd === 'clear_shell_tab_state') {
        return Promise.resolve();
      }
      if (cmd === 'execute_mql_query') {
        return Promise.resolve([
          JSON.stringify({ _id: '1', name: 'Alice Smith', event_type: 'page_view' }),
        ]);
      }
      return Promise.resolve([]);
    });
  });

  it('starts a shell on an MQLens Server connection, which has no URI', async () => {
    render(
      <MongoShell
        connectionId="server-conn"
        connectionName="Orders"
        connectionUri=""
        server
        databaseName="orders"
      />
    );

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('start_mongosh_session', expect.objectContaining({
        connectionId: 'server-conn',
        uri: '',
        database: 'orders',
      }))
    );
  });

  it('does not report this machine’s mongosh for a shell running on MQLens Server', async () => {
    render(
      <MongoShell connectionId="server-conn" connectionName="Orders" connectionUri="" server databaseName="orders" />
    );

    fireEvent.click(await screen.findByRole('tab', { name: /console/i }));
    expect(await screen.findByText(/Using MongoDB: 7.0.5\s+Using Mongosh: on MQLens Server/)).toBeInTheDocument();
    expect(mockInvoke).not.toHaveBeenCalledWith('test_mongosh_path', expect.anything());
  });

  it('says why a shell failed to start on MQLens Server, not that mongosh is missing here', async () => {
    const base = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation((cmd, args) =>
      cmd === 'start_mongosh_session' ? Promise.reject('MQLens Server is unavailable') : base(cmd, args)
    );
    render(
      <MongoShell connectionId="server-conn" connectionName="Orders" connectionUri="" server databaseName="orders" />
    );

    const gate = await screen.findByTestId('shell-server-failed');
    expect(gate).toHaveTextContent('MQLens Server is unavailable');
    expect(screen.queryByText('MongoShell requires mongosh')).not.toBeInTheDocument();
    expect(screen.queryByTestId('shell-browse-mongosh-btn')).not.toBeInTheDocument();
    expect(mockInvoke).not.toHaveBeenCalledWith('detect_mongosh_binary', expect.anything());

    const starts = () => mockInvoke.mock.calls.filter((c) => c[0] === 'start_mongosh_session').length;
    const before = starts();
    fireEvent.click(screen.getByTestId('gate-retry'));
    await waitFor(() => expect(starts()).toBe(before + 1));
  });

  it('auto-runs initial find command and shows documents in Data Viewer', async () => {
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="user_analytics"
        collectionName="events"
        initialCommand="db.events.find({}).limit(50)"
      />
    );

    expect(await screen.findByText('Data Viewer')).toBeInTheDocument();
    expect(await screen.findByText(/"Alice Smith"/)).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith('start_mongosh_session', expect.objectContaining({
      connectionId: 'conn-1',
      uri: 'mongodb://prod-replica-set',
      database: 'user_analytics',
      mongoshPath: '/usr/local/bin/mongosh',
    }));
    expect(mockInvoke).toHaveBeenCalledWith('run_mongosh_command', expect.objectContaining({
      sessionId: 'shell-session-1',
      command: 'db.events.find({}).limit(50)',
    }));
    fireEvent.click(screen.getByRole('tab', { name: /console/i }));
    expect(await screen.findByText(/Current Mongosh Log ID:/)).toBeInTheDocument();
    expect(screen.getByText(/Connecting to: mock/)).toBeInTheDocument();
    expect(screen.queryByText(/mongodb:\/\/prod-replica-set/)).not.toBeInTheDocument();
    expect(screen.getByText(/Using MongoDB: 7.0.5\s+Using Mongosh: 2.1.1/)).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith('execute_mql_query', expect.objectContaining({
      id: 'conn-1',
      database: 'user_analytics',
      collection: 'events',
      filter: '{}',
      limit: 50,
      skip: 0,
    }));
  });

  it('runs a multi-line script one-shot in JavaScript mode, not down the warm session', async () => {
    // A pasted script is a program, not a typed command. Feeding it to the REPL
    // a line at a time is what made big scripts — especially ones that call
    // quit() — unpredictable, so a multi-line run goes to `run_mongosh_script`,
    // which executes it as one `mongosh --file` program.
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="sales_db"
      />
    );
    await screen.findByText(/mongosh session attached/);

    const script = 'print("one")\nprint("two")\nquit(0)';
    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: script } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    await waitFor(() => {
      expect(mockInvoke.mock.calls.some((c) => c[0] === 'run_mongosh_script')).toBe(true);
    });
    const call = mockInvoke.mock.calls.find((c) => c[0] === 'run_mongosh_script');
    expect(call?.[1]).toMatchObject({
      connectionId: 'conn-1',
      uri: 'mongodb://prod-replica-set',
      database: 'sales_db',
      mongoshPath: '/usr/local/bin/mongosh',
      script,
    });
    // The warm session never saw the script.
    expect(
      mockInvoke.mock.calls.some(
        (c) => c[0] === 'run_mongosh_command' && String(c[1]?.command ?? '').includes('print')
      )
    ).toBe(false);
    expect(await screen.findByText('script result')).toBeInTheDocument();
  });

  it('prints the value of each bare expression in a multi-line run, as the REPL and Studio 3T do', async () => {
    // `mongosh --file` and `load()` print nothing for a bare expression, so
    // running two counts showed neither. The script is sent with each one
    // wrapped to print its value.
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="sales_db"
      />
    );
    await screen.findByText(/mongosh session attached/);

    const script = 'db.a.countDocuments({})\ndb.b.countDocuments({})';
    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: script } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    await waitFor(() => {
      expect(mockInvoke.mock.calls.some((c) => c[0] === 'run_mongosh_script')).toBe(true);
    });
    const sent = String(mockInvoke.mock.calls.find((c) => c[0] === 'run_mongosh_script')?.[1]?.script);
    expect(sent).toBe(echoValues(script));
    expect(sent).not.toBe(script);
  });

  it('runs a multi-line script as a script on an MQLens Server connection, in its live session', async () => {
    // A server shell has no local mongosh or URI for a one-shot run. The script
    // runs in the tab's session on the server, so it names that session: Stop,
    // and everything else that ends a session, ends the script with it.
    render(
      <MongoShell connectionId="server-conn" connectionName="Orders" connectionUri="" server databaseName="orders" />
    );
    await screen.findByText(/mongosh session attached/);

    const script = 'for (let i = 0; i < 2; i++) {\n  print(i)\n}';
    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: script } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('run_mongosh_script', expect.objectContaining({
        connectionId: 'server-conn',
        sessionId: 'shell-session-1',
        database: 'orders',
        script,
      }))
    );
    expect(mockInvoke.mock.calls.some((c) => c[0] === 'run_mongosh_command' && c[1]?.command === script)).toBe(false);
    expect(await screen.findByText('script result')).toBeInTheDocument();
  });

  it('runs a multi-line script down the signed-in session on a MONGODB-OIDC connection (#518)', async () => {
    // A one-shot mongosh is a new process with no token, so every multi-line
    // run on an OIDC connection opened another browser sign-in.
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://idp-cluster/?authMechanism=MONGODB-OIDC"
        databaseName="sales_db"
      />
    );
    await screen.findByText(/mongosh session attached/);

    const script = 'db.users.find({\n  active: true\n}).limit(1)';
    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: script } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    // The session runs it with load(), which prints a bare value no more than
    // --file does, so it goes with its value printed.
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('run_mongosh_command', expect.objectContaining({
        sessionId: 'shell-session-1',
        command: echoValues(script),
      }))
    );
    expect(mockInvoke.mock.calls.some((c) => c[0] === 'run_mongosh_script')).toBe(false);
  });

  it('keeps a single typed command on the warm session', async () => {
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="sales_db"
      />
    );
    await screen.findByText(/mongosh session attached/);

    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'db.stats()' } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    await waitFor(() => {
      expect(
        mockInvoke.mock.calls.some((c) => c[0] === 'run_mongosh_command' && c[1]?.command === 'db.stats()')
      ).toBe(true);
    });
    expect(mockInvoke.mock.calls.some((c) => c[0] === 'run_mongosh_script')).toBe(false);
  });

  it('runs edited shell command and renders returned documents', async () => {
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="sales_db"
        collectionName="customers"
      />
    );

    // The shell is gated until the mongosh session attaches.
    await screen.findByText(/mongosh session attached/);

    fireEvent.change(screen.getByLabelText('mongosh editor'), {
      target: { value: 'db.customers.find({ name: "Alice Smith" }).limit(10)' },
    });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    await waitFor(() => {
      expect(screen.getByText('Data Viewer')).toBeInTheDocument();
    });
    // Exact match: the editor textarea also contains the substring "Alice Smith",
    // but only the result document renders it as a standalone JSON string token.
    expect(await screen.findByText('"Alice Smith"')).toBeInTheDocument();
  });

  it('prints getIndexes() as the index specs list_indexes returns, like mongosh', async () => {
    const defaultInvoke = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation((cmd: string, args: any) => {
      if (cmd === 'list_indexes') {
        return Promise.resolve([
          { name: '_id_', keys: '{"_id":1}', unique: false, sparse: false },
          { name: 'email_1', keys: '{"email":1}', unique: true, sparse: false },
          { name: 'city_1_age_-1', keys: '{"city":1,"age":-1}', unique: false, sparse: true },
          { name: 'loc_2dsphere', keys: '{"loc":"2dsphere"}', unique: false, sparse: false },
          { name: 'profile.email_1', keys: '{"profile.email":1}', unique: false, sparse: false },
          { name: '$**_1', keys: '{"$**":1}', unique: false, sparse: false },
        ]);
      }
      return defaultInvoke(cmd, args);
    });
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="sales_db"
      />
    );
    await screen.findByText(/mongosh session attached/);

    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'db.customers.getIndexes()' } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    const expected = [
      '[',
      '  {',
      '    key: {',
      '      _id: 1',
      '    },',
      "    name: '_id_'",
      '  },',
      '  {',
      '    key: {',
      '      email: 1',
      '    },',
      "    name: 'email_1',",
      '    unique: true',
      '  },',
      '  {',
      '    key: {',
      '      city: 1,',
      '      age: -1',
      '    },',
      "    name: 'city_1_age_-1',",
      '    sparse: true',
      '  },',
      '  {',
      '    key: {',
      "      loc: '2dsphere'",
      '    },',
      "    name: 'loc_2dsphere'",
      '  },',
      // Non-identifier keys are quoted, as mongosh prints them.
      '  {',
      '    key: {',
      "      'profile.email': 1",
      '    },',
      "    name: 'profile.email_1'",
      '  },',
      '  {',
      '    key: {',
      "      '$**': 1",
      '    },',
      "    name: '$**_1'",
      '  }',
      ']',
    ].join('\n');
    const transcript = screen.getByTestId('shell-transcript');
    await waitFor(() => expect(transcript.textContent).toContain(expected));
    expect(mockInvoke).toHaveBeenCalledWith('list_indexes', {
      id: 'conn-1',
      db: 'sales_db',
      collection: 'customers',
    });
  });

  it('opens the AI panel; Insert fills the command box without running', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
      if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
      if (cmd === 'start_mongosh_session')
        return Promise.resolve({ session_id: 'shell-session-1', stdout: [], stderr: [] });
      if (cmd === 'run_mongosh_command') return Promise.resolve({ stdout: ['ok'], stderr: [] });
      if (cmd === 'stop_mongosh_session') return Promise.resolve();
      if (cmd === 'generate_mql_query') {
        return Promise.resolve(
          { query: JSON.stringify({ explanation: 'Counts users.', queryType: 'aggregate', pipeline: [{ $count: 'n' }] }) }
        );
      }
      return Promise.resolve([]);
    });

    render(
      <MongoShell
        connectionId="c1"
        connectionName="local"
        connectionUri="mongodb://x"
        databaseName="test-db"
        collectionName="users"
      />
    );

    // Wait for the session to attach so the shell (and AI toggle) render.
    await screen.findByText(/mongosh session attached/);

    fireEvent.click(screen.getByTestId('shell-ai-toggle'));
    fireEvent.change(screen.getByTestId('chat-input'), { target: { value: 'count users' } });
    fireEvent.click(screen.getByTestId('chat-send-btn'));

    await waitFor(() => expect(screen.getByTestId('chat-insert-btn')).toBeInTheDocument());

    const runCalls = () => mockInvoke.mock.calls.filter((c) => c[0] === 'run_mongosh_command').length;
    const before = runCalls();
    fireEvent.click(screen.getByTestId('chat-insert-btn'));
    expect(runCalls()).toBe(before); // Insert does not execute.

    // The runnable aggregate command is dropped into the editor.
    expect((screen.getByLabelText('mongosh editor') as HTMLTextAreaElement).value).toContain(
      'db.users.aggregate('
    );
    // It gets there through useMonacoValue, not the library's `value` prop,
    // whose late write landed on the next keystroke and erased it.
    expect(lastEditorProps?.value).toBeUndefined();
    expect(lastEditorProps?.defaultValue).toContain('db.users.aggregate(');
  });

  // mongosh is a REPL: errors surface when a command runs, not as squiggles
  // under half-typed JavaScript.
  it('turns off script validation when the editor mounts', async () => {
    render(
      <MongoShell
        connectionId="c1"
        connectionName="local"
        connectionUri="mongodb://x"
        databaseName="test-db"
      />
    );
    await screen.findByText(/mongosh session attached/);

    const monaco = createFakeMonaco();
    const editor = {
      getValue: () => (lastEditorProps?.defaultValue as string | undefined) ?? '',
      getModel: () => ({ uri: { toString: () => 'inmemory://shell' }, getVersionId: () => 1 }),
      onKeyDown: vi.fn(),
      onDidDispose: vi.fn(),
      focus: vi.fn(),
    };
    act(() => {
      (lastEditorProps!.onMount as (ed: unknown, m: unknown) => void)(editor, monaco);
    });

    expect(monaco.typescript.javascriptDefaults.setDiagnosticsOptions).toHaveBeenCalledWith({
      noSemanticValidation: true,
      noSyntaxValidation: true,
      noSuggestionDiagnostics: true,
    });
  });

  // Regression test: shell:mongoShell.toolbar.aiToggleLabel previously shipped
  // "KI" (the German abbreviation) in the *English* catalog, so English users
  // saw a toggle labelled "KI" instead of "AI". Locked down here under the
  // English locale that src/test/setup.ts initialises i18next with.
  it('renders the AI toggle button labelled "AI" under the English locale', async () => {
    render(
      <MongoShell
        connectionId="c1"
        connectionName="local"
        connectionUri="mongodb://x"
        databaseName="test-db"
        collectionName="users"
      />
    );

    await screen.findByText(/mongosh session attached/);

    const toggle = screen.getByTestId('shell-ai-toggle');
    expect(toggle).toHaveTextContent('AI');
    expect(toggle).not.toHaveTextContent('KI');
  });

  it('runs a multi-statement JS script one-shot, not down the warm session', async () => {
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="user_analytics"
        collectionName="events"
      />
    );

    // Wait for the mongosh session to attach before running a script.
    await screen.findByText(/mongosh session attached/);

    fireEvent.change(screen.getByLabelText('mongosh editor'), {
      target: { value: 'const n = 2;\nprintjson(n);' },
    });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith(
        'run_mongosh_script',
        // runCommand strips a single trailing semicolon.
        expect.objectContaining({ script: 'const n = 2;\nprintjson(n)' })
      );
    });
    // A multi-line script never touches the warm REPL session...
    expect(mockInvoke.mock.calls.some((c) => c[0] === 'run_mongosh_command')).toBe(false);
    // ...nor the typed find path.
    const findCalls = mockInvoke.mock.calls.filter((c) => c[0] === 'execute_mql_query');
    expect(findCalls.length).toBe(0);
  });

  it('treats input that only starts with db.coll.find() as a script, not a bare find', async () => {
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="user_analytics"
        collectionName="events"
      />
    );
    await screen.findByText(/mongosh session attached/);

    fireEvent.change(screen.getByLabelText('mongosh editor'), {
      target: { value: 'db.events.find({}); var n = 2;' },
    });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith(
        'run_mongosh_command',
        expect.objectContaining({ command: 'db.events.find({}); var n = 2' })
      );
    });
    // It must not be reduced to a typed find().
    const findCalls = mockInvoke.mock.calls.filter((c) => c[0] === 'execute_mql_query');
    expect(findCalls.length).toBe(0);
  });

  // An unsaved connection named like a saved one keeps its own history (#615 review).
  it('keeps shell history under the scope key, not the display name', async () => {
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        scopeKey="ephemeral:trial-1"
        connectionUri="mongodb://prod-replica-set"
        databaseName="sales_db"
      />,
    );
    await screen.findByText(/mongosh session attached/);
    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'print(1)' } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith('record_shell_history', expect.objectContaining({ connectionName: 'ephemeral:trial-1' })),
    );
    expect(mockInvoke).toHaveBeenCalledWith('load_shell_history', { connectionName: 'ephemeral:trial-1' });
    const historyCalls = mockInvoke.mock.calls.filter(([cmd]) => String(cmd).includes('shell_history'));
    expect(historyCalls.every(([, args]) => args.connectionName === 'ephemeral:trial-1')).toBe(true);
  });

  it('runs a $group aggregate through execute_aggregate (not a collapsed find)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
      if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
      if (cmd === 'start_mongosh_session')
        return Promise.resolve({ session_id: 'shell-session-1', stdout: [], stderr: [] });
      if (cmd === 'run_mongosh_command') return Promise.resolve({ stdout: ['ok'], stderr: [] });
      if (cmd === 'stop_mongosh_session') return Promise.resolve();
      if (cmd === 'execute_aggregate') {
        return Promise.resolve([JSON.stringify({ serviceName: 'billing' })]);
      }
      return Promise.resolve([]);
    });

    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="cfg"
        collectionName="services"
      />
    );

    await screen.findByText(/mongosh session attached/);

    fireEvent.change(screen.getByLabelText('mongosh editor'), {
      target: {
        value: 'db.services.aggregate([{ "$group": { "_id": "$serviceName" } }, { "$project": { "_id": 0, "serviceName": "$_id" } }])',
      },
    });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    // The full pipeline goes to execute_aggregate, not a collapsed find.
    await waitFor(() => {
      expect(mockInvoke).toHaveBeenCalledWith(
        'execute_aggregate',
        expect.objectContaining({
          id: 'conn-1',
          database: 'cfg',
          collection: 'services',
          pipeline: JSON.stringify([
            { $group: { _id: '$serviceName' } },
            { $project: { _id: 0, serviceName: '$_id' } },
          ]),
        })
      );
    });
    expect(mockInvoke.mock.calls.filter((c) => c[0] === 'execute_mql_query').length).toBe(0);
    // The returned aggregate docs render in the Data Viewer.
    expect(await screen.findByText('"billing"')).toBeInTheDocument();
  });

  it('gates the shell with a setup screen when no mongosh session can start', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '' });
      if (cmd === 'test_mongosh_path') return Promise.reject('not found');
      if (cmd === 'start_mongosh_session') return Promise.reject('mongosh not found');
      return Promise.resolve([]);
    });

    const onOpenSettings = vi.fn();
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="user_analytics"
        collectionName="events"
        onOpenSettings={onOpenSettings}
      />
    );

    // Setup gate appears (failed state, after the session attempt resolves);
    // no editor is rendered.
    expect(await screen.findByTestId('gate-open-settings')).toBeInTheDocument();
    expect(screen.getByTestId('shell-session-gate')).toBeInTheDocument();
    expect(screen.queryByLabelText('mongosh editor')).toBeNull();

    // Open Settings is wired.
    fireEvent.click(screen.getByTestId('gate-open-settings'));
    expect(onOpenSettings).toHaveBeenCalled();
  });

  it('retry re-attempts the mongosh session from the gate', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '' });
      if (cmd === 'test_mongosh_path') return Promise.reject('not found');
      if (cmd === 'start_mongosh_session') return Promise.reject('mongosh not found');
      return Promise.resolve([]);
    });

    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="user_analytics"
        collectionName="events"
      />
    );

    await screen.findByTestId('gate-retry');
    const before = mockInvoke.mock.calls.filter((c) => c[0] === 'start_mongosh_session').length;
    fireEvent.click(screen.getByTestId('gate-retry'));
    await waitFor(() => {
      const after = mockInvoke.mock.calls.filter((c) => c[0] === 'start_mongosh_session').length;
      expect(after).toBeGreaterThan(before);
    });
  });

  it('shows an Install tools button on the gate that opens the guided setup dialog', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '' });
      if (cmd === 'test_mongosh_path') return Promise.reject('not found');
      if (cmd === 'start_mongosh_session') return Promise.reject('mongosh not found');
      return Promise.resolve([]);
    });

    const onInstallTools = vi.fn();
    render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="user_analytics"
        collectionName="events"
        onInstallTools={onInstallTools}
      />
    );

    fireEvent.click(await screen.findByTestId('shell-install-tools-btn'));
    expect(onInstallTools).toHaveBeenCalled();
  });

  it('re-attempts the mongosh session when reconnectSignal changes (tool-install Done)', async () => {
    mockInvoke.mockImplementation((cmd: string) => {
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '' });
      if (cmd === 'test_mongosh_path') return Promise.reject('not found');
      if (cmd === 'start_mongosh_session') return Promise.reject('mongosh not found');
      return Promise.resolve([]);
    });

    const { rerender } = render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="user_analytics"
        collectionName="events"
        reconnectSignal={0}
      />
    );

    await screen.findByTestId('shell-session-gate');
    const before = mockInvoke.mock.calls.filter((c) => c[0] === 'start_mongosh_session').length;

    rerender(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="user_analytics"
        collectionName="events"
        reconnectSignal={1}
      />
    );

    await waitFor(() => {
      const after = mockInvoke.mock.calls.filter((c) => c[0] === 'start_mongosh_session').length;
      expect(after).toBeGreaterThan(before);
    });
  });

  it('does not restart a healthy attached session when reconnectSignal changes', async () => {
    const { rerender } = render(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="user_analytics"
        collectionName="events"
        reconnectSignal={0}
      />
    );

    // Default mocks: the session attaches successfully.
    await screen.findByText(/mongosh session attached/);
    const sessionStarts = () =>
      mockInvoke.mock.calls.filter((c) => c[0] === 'start_mongosh_session').length;
    const before = sessionStarts();

    // A tool install completing bumps the signal for EVERY open shell tab —
    // a healthy session must not be torn down and restarted.
    rerender(
      <MongoShell
        connectionId="conn-1"
        connectionName="mock"
        connectionUri="mongodb://prod-replica-set"
        databaseName="user_analytics"
        collectionName="events"
        reconnectSignal={1}
      />
    );

    await waitFor(() => expect(sessionStarts()).toBe(before));
    expect(mockInvoke).not.toHaveBeenCalledWith('stop_mongosh_session', expect.anything());
    expect(screen.queryByTestId('shell-session-gate')).not.toBeInTheDocument();
  });

  it('gates a destructive AI script behind a confirm modal', async () => {
    const script = 'db.users.deleteMany({ active: false })';
    mockInvoke.mockImplementation((cmd: string) => {
      switch (cmd) {
        case 'get_mongodb_version':
          return Promise.resolve('7.0.0');
        case 'load_app_settings':
          return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
        case 'test_mongosh_path':
          return Promise.resolve('mongosh 2.0.0');
        case 'start_mongosh_session':
          return Promise.resolve({ session_id: 's1', stdout: [], stderr: [] });
        case 'run_mongosh_command':
          return Promise.resolve({ stdout: ['ok'], stderr: [] });
        case 'generate_mql_query':
          return Promise.resolve(
            { query: JSON.stringify({ explanation: 'Removes inactive users.', queryType: 'script', script }) }
          );
        default:
          return Promise.resolve(null);
      }
    });

    render(
      <MongoShell
        connectionId="c1"
        connectionName="local"
        connectionUri="mongodb://localhost:27017"
        databaseName="test"
        collectionName="users"
      />
    );

    // Wait for the mongosh session to attach (the session gate clears).
    await screen.findByTestId('mongo-shell');

    // Open the AI panel, ask for a destructive script, generate it.
    fireEvent.click(screen.getByTestId('shell-ai-toggle'));
    fireEvent.change(screen.getByTestId('chat-input'), { target: { value: 'delete inactive users' } });
    fireEvent.click(screen.getByTestId('chat-send-btn'));
    await screen.findByTestId('chat-query-card');

    // Insert & run -> the guard shows the modal instead of running.
    fireEvent.click(screen.getByTestId('chat-insert-run-btn'));
    const confirmDialog = await screen.findByTestId('destructive-confirm');
    expect(mockInvoke).not.toHaveBeenCalledWith(
      'run_mongosh_command',
      expect.objectContaining({ command: script })
    );

    // Trans (shell:mongoShell.destructiveDialog.body) matches its JSX children
    // to the catalog's <strong> by tag/index and substitutes {{operation}} in
    // as the interpolated value — verify the emitted <strong> still carries
    // the className from the source JSX rather than losing it in that swap.
    const operationEl = within(confirmDialog).getByText('deleteMany');
    expect(operationEl.tagName).toBe('STRONG');
    expect(operationEl).toHaveClass('text-foreground');

    // Run anyway -> the script actually executes.
    fireEvent.click(screen.getByTestId('destructive-run'));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        'run_mongosh_command',
        expect.objectContaining({ command: script })
      )
    );
  });

  it('cancelling a destructive AI script does not run it', async () => {
    const script = 'db.users.drop()';
    mockInvoke.mockImplementation((cmd: string) => {
      switch (cmd) {
        case 'get_mongodb_version':
          return Promise.resolve('7.0.0');
        case 'load_app_settings':
          return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
        case 'test_mongosh_path':
          return Promise.resolve('mongosh 2.0.0');
        case 'start_mongosh_session':
          return Promise.resolve({ session_id: 's1', stdout: [], stderr: [] });
        case 'run_mongosh_command':
          return Promise.resolve({ stdout: [], stderr: [] });
        case 'generate_mql_query':
          return Promise.resolve(
            { query: JSON.stringify({ explanation: 'Drops the collection.', queryType: 'script', script }) }
          );
        default:
          return Promise.resolve(null);
      }
    });

    render(
      <MongoShell
        connectionId="c1"
        connectionName="local"
        connectionUri="mongodb://localhost:27017"
        databaseName="test"
        collectionName="users"
      />
    );
    await screen.findByTestId('mongo-shell');

    fireEvent.click(screen.getByTestId('shell-ai-toggle'));
    fireEvent.change(screen.getByTestId('chat-input'), { target: { value: 'drop users' } });
    fireEvent.click(screen.getByTestId('chat-send-btn'));
    await screen.findByTestId('chat-query-card');

    fireEvent.click(screen.getByTestId('chat-insert-run-btn'));
    fireEvent.click(await screen.findByTestId('destructive-cancel'));

    // Modal dismissed and the script never ran.
    await waitFor(() => expect(screen.queryByTestId('destructive-confirm')).not.toBeInTheDocument());
    expect(mockInvoke).not.toHaveBeenCalledWith(
      'run_mongosh_command',
      expect.objectContaining({ command: script })
    );
  });

  describe('guided mongosh setup on session failure', () => {
    const renderFailedShell = (overrides: Record<string, (args: any) => any> = {}) => {
      mockInvoke.mockImplementation((cmd: string, args: any) => {
        if (overrides[cmd]) return overrides[cmd](args);
        if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
        if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '' });
        if (cmd === 'test_mongosh_path') return Promise.reject(new Error('Failed to run mongosh'));
        if (cmd === 'start_mongosh_session')
          return Promise.reject(new Error('Failed to start mongosh'));
        if (cmd === 'detect_mongosh_binary') return Promise.resolve(null);
        if (cmd === 'save_app_settings' || cmd === 'patch_app_settings') return Promise.resolve();
        return Promise.resolve([]);
      });
      render(
        <MongoShell
          connectionId="conn-1"
          connectionName="mock"
          connectionUri="mongodb://prod-replica-set"
          databaseName="sales_db"
        />
      );
    };

    it('offers a detected mongosh and saves it on confirmation', async () => {
      renderFailedShell({
        detect_mongosh_binary: () =>
          Promise.resolve({ path: '/opt/homebrew/bin/mongosh', version: '2.9.9', source: 'path' }),
      });

      expect(await screen.findByTestId('shell-detected-mongosh')).toHaveTextContent(
        /2\.9\.9.*\/opt\/homebrew\/bin\/mongosh|\/opt\/homebrew\/bin\/mongosh.*2\.9\.9/
      );
      fireEvent.click(screen.getByTestId('shell-use-detected-btn'));

      await waitFor(() => {
        expect(mockInvoke).toHaveBeenCalledWith(
          'patch_app_settings',
          { patch: { mongosh_path: '/opt/homebrew/bin/mongosh' } }
        );
      });
      // Saving retries the session.
      const sessionAttempts = mockInvoke.mock.calls.filter(([cmd]) => cmd === 'start_mongosh_session');
      await waitFor(() => {
        expect(
          mockInvoke.mock.calls.filter(([cmd]) => cmd === 'start_mongosh_session').length
        ).toBeGreaterThan(sessionAttempts.length - 1);
      });
    });

    it('lets the user browse for a binary and saves the pick', async () => {
      mockOpenDialog.mockResolvedValue('/custom/tools/mongosh');
      renderFailedShell();

      fireEvent.click(await screen.findByTestId('shell-browse-mongosh-btn'));

      await waitFor(() => {
        expect(mockInvoke).toHaveBeenCalledWith(
          'patch_app_settings',
          { patch: { mongosh_path: '/custom/tools/mongosh' } }
        );
      });
    });

    it('re-attempts the session even when the picked binary equals the configured path', async () => {
      // Same path as already configured: without an explicit retry, the state
      // update is a no-op and the session would never be re-attempted.
      mockOpenDialog.mockResolvedValue('/already/configured/mongosh');
      renderFailedShell({
        load_app_settings: () => Promise.resolve({ mongosh_path: '/already/configured/mongosh' }),
      });

      const browseBtn = await screen.findByTestId('shell-browse-mongosh-btn');
      const attemptsBefore = mockInvoke.mock.calls.filter(
        ([cmd]) => cmd === 'start_mongosh_session'
      ).length;
      fireEvent.click(browseBtn);

      await waitFor(() => {
        expect(
          mockInvoke.mock.calls.filter(([cmd]) => cmd === 'start_mongosh_session').length
        ).toBeGreaterThan(attemptsBefore);
      });
    });

    it('shows install instructions and a MongoDB docs link when nothing is found', async () => {
      renderFailedShell();

      expect(await screen.findByTestId('shell-install-hint')).toBeInTheDocument();
      const docsLink = screen.getByTestId('shell-mongosh-docs-link');
      fireEvent.click(docsLink);
      await waitFor(() => {
        expect(mockOpenUrl).toHaveBeenCalledWith(
          expect.stringContaining('mongodb.com/docs/mongodb-shell')
        );
      });
    });
  });

  describe('session survives a tab switch (#240)', () => {
    const shellProps = {
      connectionId: 'conn-1',
      connectionName: 'mock',
      connectionUri: 'mongodb://prod-replica-set',
      databaseName: 'user_analytics',
    };
    const startCalls = () =>
      mockInvoke.mock.calls.filter((c) => c[0] === 'start_mongosh_session').length;
    const stopCalls = () =>
      mockInvoke.mock.calls.filter((c) => c[0] === 'stop_mongosh_session').length;

    it('does not kill the mongosh process when the tab is switched away', async () => {
      const { unmount } = render(<MongoShell {...shellProps} sessionKey="tab-shell-1" />);
      await waitFor(() => expect(startCalls()).toBe(1));

      unmount(); // user switches to another tab

      expect(stopCalls()).toBe(0);
    });

    it('reattaches to the running session instead of spawning a second one', async () => {
      const first = render(<MongoShell {...shellProps} sessionKey="tab-shell-1" />);
      await waitFor(() => expect(startCalls()).toBe(1));
      first.unmount();

      render(<MongoShell {...shellProps} sessionKey="tab-shell-1" />); // switched back

      await waitFor(() => expect(startCalls()).toBe(1));
      expect(stopCalls()).toBe(0);
    });

    it('does not re-run the opening command on every tab switch', async () => {
      // The auto-run guard was a component ref, so it reset on each mount.
      // Invisible while the transcript was wiped on every switch — once the
      // transcript survived, the same command re-executed and piled up.
      const runs = () =>
        mockInvoke.mock.calls.filter((c) => c[0] === 'run_mongosh_command').length;

      const first = render(
        <MongoShell {...shellProps} sessionKey="tab-shell-2" initialCommand="show collections" />
      );
      await waitFor(() => expect(runs()).toBe(1));
      first.unmount();

      render(
        <MongoShell {...shellProps} sessionKey="tab-shell-2" initialCommand="show collections" />
      );
      await waitFor(() => expect(startCalls()).toBe(1));

      expect(runs()).toBe(1);
    });

    it('keeps a session that finished starting after the tab was switched away', async () => {
      // Switching tabs mid-startup used to stop the session the moment it
      // arrived, because the cancellation branch could not tell "the user left
      // this tab" from "there is nobody to own this process".
      let resolveStart: (v: unknown) => void = () => {};
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
        if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
        if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
        if (cmd === 'start_mongosh_session') return new Promise((res) => { resolveStart = res; });
        return Promise.resolve([]);
      });

      const { unmount } = render(<MongoShell {...shellProps} sessionKey="tab-shell-3" />);
      await waitFor(() => expect(startCalls()).toBe(1));
      unmount();
      resolveStart({ session_id: 'late-session', stdout: [], stderr: [] });
      await new Promise((r) => setTimeout(r, 0));

      expect(stopCalls()).toBe(0);
      expect(readShellSession('tab-shell-3')?.sessionId).toBe('late-session');
    });

    it('keeps the AI helper open with its transcript across a tab switch', async () => {
      const first = render(<MongoShell {...shellProps} sessionKey="tab-shell-ai" />);
      await waitFor(() => expect(startCalls()).toBe(1));
      fireEvent.click(screen.getByTestId('shell-ai-toggle'));
      await screen.findByTestId('ai-helper-panel');
      first.unmount();

      render(<MongoShell {...shellProps} sessionKey="tab-shell-ai" />); // switched back

      expect(await screen.findByTestId('ai-helper-panel')).toBeInTheDocument();
    });

    it('restarts the session on demand without losing the scrollback', async () => {
      render(<MongoShell {...shellProps} sessionKey="tab-shell-restart" />);
      await waitFor(() => expect(startCalls()).toBe(1));

      fireEvent.click(screen.getByTestId('shell-restart-session'));

      // Old process stopped, a new session started, banner still on screen.
      await waitFor(() => expect(stopCalls()).toBe(1));
      await waitFor(() => expect(startCalls()).toBe(2));
      expect(screen.getByText(/Current Mongosh Log ID/)).toBeInTheDocument();
    });

    it('does not clobber output another instance appended off-screen', async () => {
      // Two instances exist whenever a command is still running as the user
      // switches away and back. The mounted one used to append against its own
      // React `prev`, so its next write — and the mirror effect behind it —
      // erased whatever the other instance had finished off-screen. Driven
      // through the registry rather than a second mount, because the registry
      // IS the shared transcript the two instances race over.
      render(<MongoShell {...shellProps} sessionKey="tab-shell-merge" />);
      await screen.findByText(/mongosh session attached/);

      // What the other instance's completion does.
      const stored = readShellSession('tab-shell-merge');
      writeShellSession('tab-shell-merge', {
        entries: [...(stored?.entries ?? []), { kind: 'text', lines: ['off-screen result'] }],
      });

      // Now this instance appends.
      fireEvent.change(screen.getByLabelText('mongosh editor'), {
        target: { value: 'db.events.countDocuments({})' },
      });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

      await waitFor(() => {
        const entries = readShellSession('tab-shell-merge')?.entries ?? [];
        // The other instance's output is still there...
        expect(
          entries.some((e) => e.kind === 'text' && e.lines.includes('off-screen result'))
        ).toBe(true);
        // ...and this instance's own input landed after it.
        expect(entries.some((e) => e.kind === 'input')).toBe(true);
      });
    });

    it('shows output that another instance finished off-screen, without waiting for a local append', async () => {
      // The old instance's completion writes to the registry and has no way to
      // reach this one. Before the subscription the output simply sat there,
      // invisible until this instance appended something of its own.
      render(<MongoShell {...shellProps} sessionKey="tab-shell-live" />);
      await screen.findByText(/mongosh session attached/);

      const stored = readShellSession('tab-shell-live');
      writeShellSession('tab-shell-live', {
        entries: [...(stored?.entries ?? []), { kind: 'text', lines: ['late arrival'] }],
      });

      expect(await screen.findByText('late arrival')).toBeInTheDocument();
    });

    it('cls leaves only an empty console once the command has finished', async () => {
      // `cls` emptied this instance's state and nothing else. The command's own
      // completion then wrote the tab's session, and the watcher put the stored
      // transcript — still the full one, since the mirror effect had not run —
      // straight back over the cleared console.
      const first = render(<MongoShell {...shellProps} sessionKey="tab-shell-cls" />);
      await screen.findByText(/mongosh session attached/);
      const editor = screen.getByLabelText('mongosh editor');
      fireEvent.change(editor, { target: { value: 'db.stats()' } });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
      await screen.findByText('mongosh result');

      fireEvent.change(editor, { target: { value: 'cls' } });
      fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

      await waitFor(() => expect(readShellSession('tab-shell-cls')?.activeCommand).toBeNull());
      const transcript = screen.getByTestId('shell-transcript');
      expect(within(transcript).getByText(/Console cleared/)).toBeInTheDocument();
      expect(within(transcript).queryByText('mongosh result')).not.toBeInTheDocument();
      expect(within(transcript).queryByText(/Current Mongosh Log ID/)).not.toBeInTheDocument();
      expect(readShellSession('tab-shell-cls')?.entries).toEqual([]);

      // And it stays cleared across a tab switch.
      first.unmount();
      render(<MongoShell {...shellProps} sessionKey="tab-shell-cls" />);
      expect(screen.getByText(/Console cleared/)).toBeInTheDocument();
    });

    it('the Clear button survives a write that lands before it renders', async () => {
      render(<MongoShell {...shellProps} sessionKey="tab-shell-eraser" />);
      await screen.findByText(/mongosh session attached/);

      act(() => {
        screen.getByTitle('Clear console').click();
        // Anything else writing the tab's session in the same moment.
        writeShellSession('tab-shell-eraser', { aiOpen: false });
      });

      expect(screen.getByText(/Console cleared/)).toBeInTheDocument();
      expect(readShellSession('tab-shell-eraser')?.entries).toEqual([]);
    });

    it('shows the detected versions in the banner', async () => {
      // The version update was local-only as well, so a write that landed
      // before it rendered — the session attaching, say — put the stored
      // "detecting..." banner back, and nothing ever replaced it again.
      let resolveMongosh: (version: string) => void = () => {};
      const defaults = mockInvoke.getMockImplementation()!;
      mockInvoke.mockImplementation((cmd: string, args: unknown) =>
        cmd === 'test_mongosh_path'
          ? new Promise((res) => { resolveMongosh = res; })
          : defaults(cmd, args)
      );
      render(<MongoShell {...shellProps} sessionKey="tab-shell-banner" />);
      await screen.findByText(/mongosh session attached/);
      expect(screen.getByText(/Using Mongosh: detecting\.\.\./)).toBeInTheDocument();

      await act(async () => {
        resolveMongosh('2.1.1');
        // Lets the version update queue without rendering it (act holds the
        // render until this callback returns), then writes from elsewhere.
        await new Promise((r) => setTimeout(r, 0));
        writeShellSession('tab-shell-banner', { aiOpen: false });
      });

      expect(screen.getByText(/Using MongoDB: 7\.0\.5\s+Using Mongosh: 2\.1\.1/)).toBeInTheDocument();
      const banner = readShellSession('tab-shell-banner')?.entries[0];
      expect(banner).toMatchObject({
        kind: 'text',
        lines: expect.arrayContaining([expect.stringMatching(/Using Mongosh: 2\.1\.1/)]),
      });
    });

    it('a remount around a pending start ends up attached to exactly one child', async () => {
      // A start records nothing until it returns, so a remount partway through
      // saw an unattached tab and issued its own; the two ids then overwrote
      // each other and one child was left with nothing pointing at it.
      //
      // Which of the two guards this exercises depends on where the remount
      // lands relative to the start settling — before it, the shared pending
      // start dedupes; after it, the reattach check has to read the registry
      // live rather than the mount-time snapshot. The dedupe itself is pinned
      // deterministically in the registry suite; this covers the invariant the
      // user actually sees.
      let resolveStart: (v: unknown) => void = () => {};
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
        if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
        if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
        if (cmd === 'start_mongosh_session') return new Promise((res) => { resolveStart = res; });
        if (cmd === 'get_shell_tab_state') return Promise.resolve(null);
        return Promise.resolve([]);
      });

      const first = render(<MongoShell {...shellProps} sessionKey="tab-shell-join" />);
      await waitFor(() => expect(startCalls()).toBe(1));
      first.unmount();                                    // switched away
      render(<MongoShell {...shellProps} sessionKey="tab-shell-join" />); // and back

      // Still one start, and both instances are served by it.
      await waitFor(() => expect(startCalls()).toBe(1));
      resolveStart({ session_id: 'the-only-child', stdout: [], stderr: [] });

      await waitFor(() =>
        expect(readShellSession('tab-shell-join')?.sessionId).toBe('the-only-child')
      );
      expect(startCalls()).toBe(1);
    });

    it('stops a start that a retry has already superseded', async () => {
      // Retry tears the effect down and starts another attempt immediately.
      // Treating that like an unmount retained the first child, whose id the
      // second attempt then overwrote — leaving one mongosh process untracked.
      const starts: ((v: unknown) => void)[] = [];
      mockInvoke.mockImplementation((cmd: string) => {
        if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
        if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
        if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
        if (cmd === 'start_mongosh_session') return new Promise((res) => { starts.push(res); });
        return Promise.resolve([]);
      });

      const { rerender } = render(
        <MongoShell {...shellProps} sessionKey="tab-shell-retry" reconnectSignal={0} />
      );
      await waitFor(() => expect(starts).toHaveLength(1));

      // What a finished tool install does: bump the signal while the first
      // start is still pending.
      rerender(<MongoShell {...shellProps} sessionKey="tab-shell-retry" reconnectSignal={1} />);
      await waitFor(() => expect(starts).toHaveLength(2));

      // The first attempt only now returns — it has been replaced.
      starts[0]({ session_id: 'superseded', stdout: [], stderr: [] });
      await waitFor(() =>
        expect(
          mockInvoke.mock.calls.some(
            (c) => c[0] === 'stop_mongosh_session' && c[1]?.sessionId === 'superseded'
          )
        ).toBe(true)
      );
      // ...and it must not be the id the tab remembers.
      expect(readShellSession('tab-shell-retry')?.sessionId).not.toBe('superseded');
    });

    it('still tears the session down on unmount when it has no tab identity', async () => {
      // Callers that pass no sessionKey keep the old per-mount lifetime, so a
      // shell rendered outside the tab system cannot leak a process.
      const { unmount } = render(<MongoShell {...shellProps} />);
      await waitFor(() => expect(startCalls()).toBe(1));

      unmount();

      await waitFor(() => expect(stopCalls()).toBe(1));
    });
  });
  it('Stop ends the running command by restarting the session, and says so', async () => {
    // A script takes as long as it takes now — the backend no longer cuts it
    // off — so the user needs a way out. mongosh cannot be interrupted over a
    // pipe, so Stop restarts the session, and the pending call fails with
    // "session closed". That is the user's doing, not an error, and it must
    // read that way.
    let rejectRun!: (e: Error) => void;
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
      if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'start_mongosh_session') return Promise.resolve({ session_id: 'shell-session-1', stdout: [], stderr: [] });
      if (cmd === 'run_mongosh_command') return new Promise((_, reject) => { rejectRun = reject; });
      if (cmd === 'stop_mongosh_session') { rejectRun(new Error('mongosh session closed')); return Promise.resolve(); }
      if (cmd === 'get_shell_tab_state') return Promise.resolve(null);
      return Promise.resolve([]);
    });

    render(<MongoShell connectionId="conn-1" connectionName="Local" connectionUri="mongodb://localhost:27017" databaseName="sales_db" />);
    await screen.findByTestId('shell-restart-session');

    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'sleep(60000)' } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    // While it runs: an elapsed indicator and a Stop button in place of Run.
    const stop = await screen.findByTestId('shell-stop-command');
    expect(screen.getByTestId('shell-running-for')).toBeInTheDocument();

    fireEvent.click(stop);

    await waitFor(() => expect(screen.getByText('Command stopped.')).toBeInTheDocument());
    // Reported as stopped, never as a session error.
    expect(screen.queryByText(/mongosh session closed/)).toBeNull();
    // And ready to run again.
    expect(await screen.findByRole('button', { name: /^run$/i })).toBeInTheDocument();
  });

  it('does not offer Stop while a recognised command is in its driver phase', async () => {
    // `find` runs through mongosh and then makes a driver call to fill the
    // viewer. Stop only restarts mongosh, so during that second phase it would
    // stop nothing and the result would still land — better not to offer it.
    let resolveDriver!: (v: unknown) => void;
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
      if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'start_mongosh_session') return Promise.resolve({ session_id: 'shell-session-1', stdout: [], stderr: [] });
      if (cmd === 'run_mongosh_command') return Promise.resolve({ stdout: ['{ _id: 1 }'], stderr: [] });
      if (cmd === 'execute_mql_query') return new Promise((resolve) => { resolveDriver = resolve; });
      if (cmd === 'get_shell_tab_state') return Promise.resolve(null);
      return Promise.resolve([]);
    });

    render(<MongoShell connectionId="conn-1" connectionName="Local" connectionUri="mongodb://localhost:27017" databaseName="sales_db" />);
    await screen.findByTestId('shell-restart-session');

    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'db.customers.find({})' } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));

    // mongosh has answered; the driver call is what is pending now.
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith('execute_mql_query', expect.anything()));
    expect(screen.queryByTestId('shell-stop-command')).toBeNull();
    expect(screen.getByRole('button', { name: /^run$/i })).toBeDisabled();

    resolveDriver([JSON.stringify({ _id: 1 })]);
    await waitFor(() => expect(screen.getByRole('button', { name: /^run$/i })).not.toBeDisabled());
  });

  it('still shows a command as running after a remount, with Stop and Run disabled', async () => {
    // The tab was switched away and back while a script was running. The
    // backend is still running it; a shell that believed itself idle would
    // enable Run, and the next command would queue behind the first on the
    // backend lock with no Stop on screen to end either.
    writeShellSession('shell-tab', {
      sessionId: 'shell-session-1',
      entries: [],
      currentDb: 'sales_db',
      activeCommand: { since: Date.now() - 12_000, phase: 'mongosh', stopRequested: false },
    });
    render(<MongoShell connectionId="conn-1" connectionName="Local" connectionUri="mongodb://localhost:27017" databaseName="sales_db" sessionKey="shell-tab" />);

    expect(await screen.findByTestId('shell-stop-command')).toBeInTheDocument();
    expect(screen.getByTestId('shell-running-for')).toHaveTextContent(/1[0-9]s/);
    expect(screen.queryByRole('button', { name: /^run$/i })).toBeNull();

    // When the instance that started it finishes, this one sees it.
    writeShellSession('shell-tab', { activeCommand: null });
    expect(await screen.findByRole('button', { name: /^run$/i })).not.toBeDisabled();
  });

  it('does not report a later failure as a stop after Stop raced a completing command', async () => {
    // Stop pressed, but the command resolved before the process died: the catch
    // never ran. The flag must not survive into the next command.
    let resolveRun!: (v: unknown) => void;
    let calls = 0;
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
      if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'start_mongosh_session') return Promise.resolve({ session_id: 'shell-session-' + (++calls), stdout: [], stderr: [] });
      if (cmd === 'run_mongosh_command') {
        if (calls === 1) return new Promise((resolve) => { resolveRun = resolve; });
        return Promise.reject(new Error('genuine failure'));
      }
      if (cmd === 'stop_mongosh_session') { resolveRun({ stdout: ['done'], stderr: [] }); return Promise.resolve(); }
      if (cmd === 'get_shell_tab_state') return Promise.resolve(null);
      return Promise.resolve([]);
    });

    render(<MongoShell connectionId="conn-1" connectionName="Local" connectionUri="mongodb://localhost:27017" databaseName="sales_db" />);
    await screen.findByTestId('shell-restart-session');

    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'sleep(1)' } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
    fireEvent.click(await screen.findByTestId('shell-stop-command'));
    // The command completed — the stop lost the race.
    expect(await screen.findByText('done')).toBeInTheDocument();
    await screen.findByTestId('shell-restart-session');
    await waitFor(() => expect(screen.getByRole('button', { name: /^run$/i })).not.toBeDisabled());

    // A later, unrelated failure must read as a failure.
    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'boom()' } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
    expect(await screen.findByText(/genuine failure/)).toBeInTheDocument();
    expect(screen.queryAllByText('Command stopped.').length).toBeLessThanOrEqual(1);
  });

  it('reattaches to a command still running on the backend after a reload, and frees the shell when it ends', async () => {
    // The renderer was reloaded mid-script: the registry is empty, the backend
    // still records the command, and whoever awaited it is gone.
    let idle!: () => void;
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
      if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'claim_shell_tab_state') {
        return Promise.resolve({
          sessionId: 'shell-session-9',
          entries: [],
          currentDb: 'sales_db',
          activeCommand: { since: Date.now() - 5_000, phase: 'mongosh', stopRequested: false },
        });
      }
      if (cmd === 'await_mongosh_idle') return new Promise<void>((resolve) => { idle = resolve; });
      return Promise.resolve();
    });

    render(<MongoShell connectionId="conn-1" connectionName="Local" connectionUri="mongodb://localhost:27017" databaseName="sales_db" sessionKey="shell-tab" />);

    expect(await screen.findByTestId('shell-stop-command')).toBeInTheDocument();
    expect(screen.getByText(/still running when this shell reopened/)).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith('await_mongosh_idle', { sessionId: 'shell-session-9' });

    idle();
    expect(await screen.findByRole('button', { name: /^run$/i })).not.toBeDisabled();
    expect(readShellSession('shell-tab')?.activeCommand).toBeNull();
  });

  it('drops a reloaded command that was already past mongosh, since nothing holds the session', async () => {
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
      if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'claim_shell_tab_state') {
        return Promise.resolve({
          sessionId: 'shell-session-9',
          entries: [],
          currentDb: 'sales_db',
          activeCommand: { since: Date.now() - 5_000, phase: 'driver', stopRequested: false },
        });
      }
      return Promise.resolve();
    });

    render(<MongoShell connectionId="conn-1" connectionName="Local" connectionUri="mongodb://localhost:27017" databaseName="sales_db" sessionKey="shell-tab" />);

    // Hydration has landed once the backend's session id is in the registry;
    // until then the registry holds only this mount's own first write.
    await waitFor(() => expect(readShellSession('shell-tab')?.sessionId).toBe('shell-session-9'));
    expect(readShellSession('shell-tab')?.activeCommand).toBeNull();
    expect(mockInvoke).not.toHaveBeenCalledWith('await_mongosh_idle', expect.anything());
    expect(screen.queryByTestId('shell-stop-command')).toBeNull();
  });

  it('frees a renamed tab when the command its old shell started finishes', async () => {
    // The collection is renamed while a script runs: the registry re-keys the
    // session and React remounts the shell under the new key. The completion
    // arrives from the old instance, under the old key, with an ended epoch.
    let finish!: (v: unknown) => void;
    mockInvoke.mockImplementation((cmd) => {
      if (cmd === 'load_app_settings') return Promise.resolve({ mongosh_path: '/usr/local/bin/mongosh' });
      if (cmd === 'test_mongosh_path') return Promise.resolve('2.1.1');
      if (cmd === 'get_mongodb_version') return Promise.resolve('7.0.5');
      if (cmd === 'start_mongosh_session') return Promise.resolve({ session_id: 'shell-session-1', stdout: [], stderr: [] });
      if (cmd === 'run_mongosh_command') return new Promise((resolve) => { finish = resolve; });
      if (cmd === 'claim_shell_tab_state') return Promise.resolve(null);
      return Promise.resolve();
    });
    const shell = (key: string, sessionKey: string) => (
      <MongoShell key={key} connectionId="conn-1" connectionName="Local" connectionUri="mongodb://localhost:27017" databaseName="sales_db" sessionKey={sessionKey} />
    );
    const { rerender } = render(shell('old', 'coll-old'));
    await screen.findByTestId('shell-restart-session');
    fireEvent.change(screen.getByLabelText('mongosh editor'), { target: { value: 'sleep(1)' } });
    fireEvent.click(screen.getByRole('button', { name: /^run$/i }));
    await screen.findByTestId('shell-stop-command');

    void renameShellSession('coll-old', 'coll-new');
    rerender(shell('new', 'coll-new'));
    // Still running, as far as the renamed shell is concerned.
    expect(await screen.findByTestId('shell-stop-command')).toBeInTheDocument();

    finish({ stdout: ['done'], stderr: [] });
    expect(await screen.findByRole('button', { name: /^run$/i })).not.toBeDisabled();
    expect(readShellSession('coll-new')?.activeCommand).toBeNull();
  });

});
