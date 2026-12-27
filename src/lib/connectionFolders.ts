export interface FolderNode {
  id: string;
  name: string;
  parentId: string | null;
  shared?: boolean;
}

export const FOLDERS_STORAGE_KEY = 'mqlens_folders';
export const PROFILE_FOLDERS_STORAGE_KEY = 'mqlens_profile_folders';
export const FOLDERS_CHANGED_EVENT = 'mqlens-folders-changed';

const DEFAULT_FOLDERS: FolderNode[] = [
  { id: 'local-resources', name: 'Local resources', parentId: null, shared: false },
];

export function loadConnectionFolders(): {
  folders: FolderNode[];
  profileFolderMap: Record<string, string>;
} {
  try {
    const storedFolders = localStorage.getItem(FOLDERS_STORAGE_KEY);
    const storedMap = localStorage.getItem(PROFILE_FOLDERS_STORAGE_KEY);
    let folders: FolderNode[] = DEFAULT_FOLDERS;
    if (storedFolders) {
      folders = JSON.parse(storedFolders) as FolderNode[];
    } else {
      localStorage.setItem(FOLDERS_STORAGE_KEY, JSON.stringify(DEFAULT_FOLDERS));
    }
    const profileFolderMap: Record<string, string> = storedMap
      ? (JSON.parse(storedMap) as Record<string, string>)
      : {};
    return { folders, profileFolderMap };
  } catch {
    return { folders: DEFAULT_FOLDERS, profileFolderMap: {} };
  }
}

export function saveConnectionFolders(
  folders: FolderNode[],
  profileFolderMap: Record<string, string>,
): void {
  localStorage.setItem(FOLDERS_STORAGE_KEY, JSON.stringify(folders));
  localStorage.setItem(PROFILE_FOLDERS_STORAGE_KEY, JSON.stringify(profileFolderMap));
  window.dispatchEvent(new Event(FOLDERS_CHANGED_EVENT));
}

export function notifyFoldersChanged(): void {
  window.dispatchEvent(new Event(FOLDERS_CHANGED_EVENT));
}

/**
 * The user's own order of saved connections: a flat list of profile ids.
 *
 * A connection's place inside its folder is its rank in this list; folder
 * membership stays in `mqlens_profile_folders`. Nothing writes it until the
 * user first reorders, so a user who never did keeps name order.
 */
export const CONNECTION_ORDER_STORAGE_KEY = 'mqlens_connection_order';

export function loadConnectionOrder(): string[] {
  try {
    const raw = localStorage.getItem(CONNECTION_ORDER_STORAGE_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === 'string') : [];
  } catch {
    return [];
  }
}

export function saveConnectionOrder(order: string[]): void {
  localStorage.setItem(CONNECTION_ORDER_STORAGE_KEY, JSON.stringify(order));
  window.dispatchEvent(new Event(FOLDERS_CHANGED_EVENT));
}

const byName = (a: { name: string }, b: { name: string }) =>
  a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });

/** Listed ids first, by rank; unlisted ones after them, by name. Unknown ids in `order` are ignored. */
export function sortByConnectionOrder<P extends { id: string; name: string }>(profiles: P[], order: string[]): P[] {
  const rank = new Map<string, number>();
  order.forEach((id, i) => { if (!rank.has(id)) rank.set(id, i); });
  return [...profiles].sort((a, b) => {
    const ra = rank.get(a.id);
    const rb = rank.get(b.id);
    if (ra !== undefined && rb !== undefined) return ra - rb;
    if (ra !== undefined) return -1;
    if (rb !== undefined) return 1;
    return byName(a, b);
  });
}

/** The folder a connection shows in: '' (root) when unmapped or mapped to a folder that no longer exists. */
export function folderOf(id: string, folders: FolderNode[], folderMap: Record<string, string>): string {
  const f = folderMap[id];
  return f && folders.some((folder) => folder.id === f) ? f : '';
}

export interface ConnectionGroup<P> {
  /** null for the root group (connections in no folder). */
  folder: FolderNode | null;
  profiles: P[];
}

/** Connections grouped by folder, in folder order, then the root group; each group in custom order. */
export function groupConnections<P extends { id: string; name: string }>(
  profiles: P[],
  folders: FolderNode[],
  folderMap: Record<string, string>,
  order: string[],
): ConnectionGroup<P>[] {
  const sorted = sortByConnectionOrder(profiles, order);
  const groups: ConnectionGroup<P>[] = folders.map((folder) => ({
    folder,
    profiles: sorted.filter((p) => folderOf(p.id, folders, folderMap) === folder.id),
  }));
  groups.push({ folder: null, profiles: sorted.filter((p) => folderOf(p.id, folders, folderMap) === '') });
  return groups;
}

/** Every connection id in display order (folders in order, then root). */
export function flatConnectionOrder<P extends { id: string; name: string }>(
  profiles: P[],
  folders: FolderNode[],
  folderMap: Record<string, string>,
  order: string[],
): string[] {
  return groupConnections(profiles, folders, folderMap, order).flatMap((g) => g.profiles.map((p) => p.id));
}

/**
 * Move connection `id` to just before `beforeId` (or to the end when null).
 *
 * Returns the full new order — every current id, so after the first reorder
 * the list is complete; ids of deleted connections are dropped. Folder
 * membership is the caller's: this only changes rank.
 */
export function moveConnection<P extends { id: string; name: string }>(
  order: string[],
  profiles: P[],
  folders: FolderNode[],
  folderMap: Record<string, string>,
  id: string,
  beforeId: string | null,
): string[] {
  const full = flatConnectionOrder(profiles, folders, folderMap, order).filter((x) => x !== id);
  if (!profiles.some((p) => p.id === id)) return full;
  const at = beforeId === null ? -1 : full.indexOf(beforeId);
  if (at === -1) full.push(id);
  else full.splice(at, 0, id);
  return full;
}

/** Move a folder to position `toIndex` (clamped) in the folder list. */
export function moveFolder(folders: FolderNode[], folderId: string, toIndex: number): FolderNode[] {
  const from = folders.findIndex((f) => f.id === folderId);
  if (from === -1) return folders;
  const next = [...folders];
  const [moved] = next.splice(from, 1);
  next.splice(Math.max(0, Math.min(toIndex, next.length)), 0, moved);
  return next;
}
