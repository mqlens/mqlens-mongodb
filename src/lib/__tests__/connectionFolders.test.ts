import { describe, it, expect, beforeEach, vi } from 'vitest';
import {
  CONNECTION_ORDER_STORAGE_KEY,
  FOLDERS_CHANGED_EVENT,
  groupConnections,
  loadConnectionOrder,
  moveConnection,
  moveFolder,
  saveConnectionOrder,
  sortByConnectionOrder,
  type FolderNode,
} from '../connectionFolders';

const p = (id: string, name: string) => ({ id, name });
const profiles = [p('c', 'Cache'), p('a', 'Analytics'), p('b', 'Billing'), p('d', 'Docs')];
const folders: FolderNode[] = [
  { id: 'f-1', name: 'One', parentId: null },
  { id: 'f-2', name: 'Two', parentId: null },
];
const ids = (list: { id: string }[]) => list.map((x) => x.id);

describe('connection order', () => {
  beforeEach(() => localStorage.clear());

  it('falls back to name order when nothing was reordered', () => {
    expect(ids(sortByConnectionOrder(profiles, []))).toEqual(['a', 'b', 'c', 'd']);
  });

  it('puts listed ids first by rank and unlisted ones after them by name', () => {
    expect(ids(sortByConnectionOrder(profiles, ['d', 'b']))).toEqual(['d', 'b', 'a', 'c']);
  });

  it('ignores ids in the list that no connection has', () => {
    expect(ids(sortByConnectionOrder(profiles, ['gone', 'c', 'also-gone']))).toEqual(['c', 'a', 'b', 'd']);
  });

  it('groups by folder in folder order, then the root, each in custom order', () => {
    const groups = groupConnections(profiles, folders, { a: 'f-2', b: 'f-2', c: 'missing-folder' }, ['b', 'a']);
    expect(groups.map((g) => g.folder?.id ?? null)).toEqual(['f-1', 'f-2', null]);
    expect(groups.map((g) => ids(g.profiles))).toEqual([[], ['b', 'a'], ['c', 'd']]);
  });

  it('moves a connection within its folder and writes the full order on the first reorder', () => {
    const order = moveConnection([], profiles, folders, {}, 'd', 'b');
    expect(order).toEqual(['a', 'd', 'b', 'c']);
  });

  it('moves a connection to the end when no row follows it', () => {
    expect(moveConnection([], profiles, folders, {}, 'a', null)).toEqual(['b', 'c', 'd', 'a']);
  });

  it('moves a connection across folders: the caller sets the folder, the rank follows the target row', () => {
    const map = { a: 'f-1', b: 'f-1' };
    const order = moveConnection([], profiles, folders, map, 'd', 'b');
    const groups = groupConnections(profiles, folders, { ...map, d: 'f-1' }, order);
    expect(ids(groups[0].profiles)).toEqual(['a', 'd', 'b']);
    expect(ids(groups[2].profiles)).toEqual(['c']);
  });

  it('drops deleted ids when it writes', () => {
    expect(moveConnection(['gone', 'b', 'a'], profiles, folders, {}, 'c', null)).toEqual(['b', 'a', 'd', 'c']);
  });

  it('moves a folder and clamps the index', () => {
    expect(moveFolder(folders, 'f-2', 0).map((f) => f.id)).toEqual(['f-2', 'f-1']);
    expect(moveFolder(folders, 'f-1', 99).map((f) => f.id)).toEqual(['f-2', 'f-1']);
    expect(moveFolder(folders, 'nope', 0)).toBe(folders);
  });

  it('saves and loads the order, and tells listeners', () => {
    const listener = vi.fn();
    window.addEventListener(FOLDERS_CHANGED_EVENT, listener);
    saveConnectionOrder(['b', 'a']);
    window.removeEventListener(FOLDERS_CHANGED_EVENT, listener);
    expect(listener).toHaveBeenCalled();
    expect(loadConnectionOrder()).toEqual(['b', 'a']);
  });

  it('reads a broken or foreign value as no order', () => {
    localStorage.setItem(CONNECTION_ORDER_STORAGE_KEY, '{bad');
    expect(loadConnectionOrder()).toEqual([]);
    localStorage.setItem(CONNECTION_ORDER_STORAGE_KEY, '{"a":1}');
    expect(loadConnectionOrder()).toEqual([]);
  });
});
