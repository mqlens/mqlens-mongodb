// End-to-end entry (#396), loaded only by e2e/index.html.
//
// Builds the fake backend from the test's seed and installs it on Tauri's IPC
// before any app module loads, then boots the real app from src/main.tsx.
// Nothing here ships: the app's own index.html loads src/main.tsx directly.
import { loader } from '@monaco-editor/react';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { Backend, type InvokeArgs } from './backend';
import { registerAdminHandlers } from './handlers/admin';
import { registerAiHandlers } from './handlers/ai';
import { registerAppHandlers } from './handlers/app';
import { registerDataHandlers } from './handlers/data';
import { registerGridFsHandlers } from './handlers/gridfs';
import { registerServerModeHandlers } from './handlers/serverMode';
import { registerShellHandlers } from './handlers/shell';
import { registerStreamHandlers } from './handlers/streams';
import { registerTransferHandlers } from './handlers/transfer';
import type { Seed } from './seed';
import { createState } from './state';

declare global {
  interface Window {
    /** Set by the test fixture before the page loads. */
    __MQLENS_E2E_SEED__?: Seed;
    /** Handle for tests: inspect calls and state, inject failures, emit events. */
    __MQLENS_E2E__?: Backend;
    /** The Monaco instance the app's editors use, for tests that set editor text. */
    __MQLENS_E2E_MONACO__?: () => Promise<unknown>;
  }
}

const seed = window.__MQLENS_E2E_SEED__ ?? {};
const state = createState(seed);
const backend = new Backend(state);
registerAdminHandlers(backend, state);
registerAiHandlers(backend, state);
registerAppHandlers(backend, state);
registerDataHandlers(backend, state);
registerGridFsHandlers(backend, state);
registerServerModeHandlers(backend, state);
registerShellHandlers(backend, state);
registerStreamHandlers(backend, state);
registerTransferHandlers(backend, state);
for (const [cmd, message] of Object.entries(seed.failures ?? {})) backend.failNext(cmd, message);
window.__MQLENS_E2E__ = backend;
// Monaco's ES-module build sets no global. The loader hands back the one
// instance the app's editors share, which src/main.tsx configures (see
// src/lib/monacoSetup.ts) exactly as it does in the shipped app.
window.__MQLENS_E2E_MONACO__ = () => loader.init();

mockWindows(seed.windowLabel ?? 'main');
mockIPC((cmd, args) => backend.handle(cmd, args as InvokeArgs), { shouldMockEvents: true });

// A dynamic import on purpose: a static one would be hoisted and run the app
// before the mocks above exist.
void import('../../src/main.tsx');
