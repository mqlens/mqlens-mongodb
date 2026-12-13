import React, { useCallback, useEffect, useRef, useState } from 'react';
import { KeyRound, Plus, Pencil, Trash2, RefreshCw, Loader2, AlertCircle, X, ScrollText } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Dialog, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { DraggableDialogContent } from '@/components/ui/draggable-dialog-content';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { ScrollArea } from '@/components/ui/scroll-area';
import { useDialogs } from './dialogs/DialogProvider';
import { useEscapeClose } from '../lib/useEscapeClose';
import {
  listCustomRoles,
  listRoles,
  createRole,
  updateRole,
  dropRole,
  type CustomRole,
  type Privilege,
  type RoleSpec,
} from '../lib/usersApi';

/** A database/collection resource: the one kind, with cluster, the editor edits. */
const isCollectionResource = (r: Record<string, unknown>) =>
  Object.keys(r).length === 2 && typeof r.db === 'string' && typeof r.collection === 'string';
const isClusterResource = (r: Record<string, unknown>) => Object.keys(r).length === 1 && r.cluster === true;

const resourceLabel = (r: Record<string, unknown>) =>
  isCollectionResource(r) ? `${r.db}.${r.collection || '*'}` : isClusterResource(r) ? 'cluster' : JSON.stringify(r);

/** One privilege row of the editor. `other` keeps a resource it cannot edit, to send back untouched. */
interface PrivilegeDraft {
  kind: 'collection' | 'cluster' | 'other';
  db: string;
  collection: string;
  actions: string;
  resource: Record<string, unknown>;
}

const withRole = (names: string[], role: string) => (role && !names.includes(role) ? [role, ...names] : names);

const toDraft = (p: Privilege): PrivilegeDraft => ({
  kind: isCollectionResource(p.resource) ? 'collection' : isClusterResource(p.resource) ? 'cluster' : 'other',
  db: typeof p.resource.db === 'string' ? p.resource.db : '',
  collection: typeof p.resource.collection === 'string' ? p.resource.collection : '',
  actions: p.actions.join(', '),
  resource: p.resource,
});

const fromDraft = (d: PrivilegeDraft): Privilege => ({
  resource:
    // Names as typed: whitespace is part of a collection name, and '' means every collection.
    d.kind === 'collection' ? { db: d.db, collection: d.collection } : d.kind === 'cluster' ? { cluster: true } : d.resource,
  actions: d.actions.split(',').map((a) => a.trim()).filter(Boolean),
});

interface RoleEditorProps {
  connectionId: string;
  database: string;
  databases: string[];
  role?: CustomRole;
  onClose: () => void;
  onSaved: () => void;
}

const RoleEditorModal: React.FC<RoleEditorProps> = ({ connectionId, database, databases, role, onClose, onSaved }) => {
  const { t } = useTranslation('admin');
  const { toast } = useDialogs();
  const [name, setName] = useState(role?.role ?? '');
  const [privileges, setPrivileges] = useState<PrivilegeDraft[]>(role?.privileges.map(toDraft) ?? []);
  const [inherited, setInherited] = useState<RoleSpec[]>(role?.roles.map((r) => ({ ...r })) ?? []);
  /** The role names of each database an inherited row points at. */
  const [roleNamesByDb, setRoleNamesByDb] = useState<Map<string, string[]>>(new Map());
  const requested = useRef(new Set<string>());
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEscapeClose(true, onClose);

  useEffect(() => {
    for (const db of new Set(inherited.map((r) => r.db))) {
      if (requested.current.has(db)) continue;
      requested.current.add(db);
      listRoles(connectionId, db)
        .then((rs) => setRoleNamesByDb((prev) => new Map(prev).set(db, [...new Set(rs.map((r) => r.role))])))
        .catch(() => undefined);
    }
  }, [connectionId, inherited]);

  const setPrivilege = (i: number, change: Partial<PrivilegeDraft>) =>
    setPrivileges((prev) => prev.map((p, j) => (j === i ? { ...p, ...change } : p)));
  const setInheritedRole = (i: number, change: Partial<RoleSpec>) =>
    setInherited((prev) => prev.map((r, j) => (j === i ? { ...r, ...change } : r)));

  const save = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    setSaving(true);
    try {
      const save = role ? updateRole : createRole;
      // An update targets the role that was opened, its name exactly as stored.
      const roleName = role ? role.role : name.trim();
      await save(connectionId, database, roleName, privileges.map(fromDraft), inherited);
      toast(t(role ? 'rolesView.toast.updated' : 'rolesView.toast.created', { name: roleName }), 'success');
      onSaved();
    } catch (err: any) {
      setError(String(err?.message || err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog open onOpenChange={() => {}}>
      <DraggableDialogContent
        resetKey={role ?? 'new'}
        defaultWidth={620}
        defaultHeight={600}
        minWidth={460}
        minHeight={380}
        hideClose
        className="flex min-h-0 flex-col gap-0 p-0"
        data-testid="role-editor-modal"
        onPointerDownOutside={(e) => e.preventDefault()}
        onInteractOutside={(e) => e.preventDefault()}
      >
        <DialogHeader
          data-dialog-drag-handle
          className="flex cursor-grab flex-row items-center justify-between border-b border-border px-4 py-3 active:cursor-grabbing"
        >
          <DialogTitle className="flex items-center gap-2 text-sm">
            <KeyRound size={14} className="text-primary" />
            {role ? t('rolesView.editor.titleEdit', { role: role.role }) : t('rolesView.editor.titleNew', { database })}
          </DialogTitle>
          <Button type="button" variant="ghost" size="icon" className="h-7 w-7" onClick={onClose} aria-label={t('rolesView.editor.close')} data-testid="close-role-editor">
            <X size={13} />
          </Button>
        </DialogHeader>
        <form onSubmit={save} className="flex min-h-0 flex-1 flex-col">
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-4">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="role-name-input">{t('rolesView.editor.name')}</Label>
              <Input id="role-name-input" value={name} onChange={(e) => setName(e.target.value)} disabled={!!role} data-testid="role-name-input" />
            </div>

            <div className="flex flex-col gap-2">
              <Label>{t('rolesView.editor.privileges')}</Label>
              {privileges.map((p, i) => (
                <div key={i} className="flex items-center gap-2" data-testid={`privilege-row-${i}`}>
                  {p.kind === 'other' ? (
                    <code className="flex-[2] truncate text-xs text-muted-foreground" title={t('rolesView.editor.otherResource')}>
                      {JSON.stringify(p.resource)}
                    </code>
                  ) : (
                    <>
                      <Select value={p.kind} onValueChange={(kind) => setPrivilege(i, { kind: kind as PrivilegeDraft['kind'] })}>
                        <SelectTrigger className="w-[150px]" data-testid={`privilege-kind-${i}`}>
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="collection">{t('rolesView.editor.kindCollection')}</SelectItem>
                          <SelectItem value="cluster">{t('rolesView.editor.kindCluster')}</SelectItem>
                        </SelectContent>
                      </Select>
                      {p.kind === 'collection' && (
                        <>
                          <Input className="flex-1" value={p.db} onChange={(e) => setPrivilege(i, { db: e.target.value })} placeholder={t('rolesView.editor.database')} data-testid={`privilege-db-${i}`} />
                          <Input className="flex-1" value={p.collection} onChange={(e) => setPrivilege(i, { collection: e.target.value })} placeholder={t('rolesView.editor.anyCollection')} data-testid={`privilege-collection-${i}`} />
                        </>
                      )}
                    </>
                  )}
                  <Input className="flex-[1.5]" value={p.actions} onChange={(e) => setPrivilege(i, { actions: e.target.value })} placeholder={t('rolesView.editor.actions')} data-testid={`privilege-actions-${i}`} />
                  <Button type="button" variant="ghost" size="icon" className="h-8 w-8 text-destructive hover:text-destructive" onClick={() => setPrivileges((prev) => prev.filter((_, j) => j !== i))} title={t('rolesView.editor.removePrivilege')} data-testid={`remove-privilege-${i}`}>
                    <Trash2 size={13} />
                  </Button>
                </div>
              ))}
              <Button type="button" variant="outline" size="sm" className="w-fit text-xs" onClick={() => setPrivileges((prev) => [...prev, { kind: 'collection', db: database, collection: '', actions: '', resource: {} }])} data-testid="add-privilege-btn">
                <Plus size={12} />
                {t('rolesView.editor.addPrivilege')}
              </Button>
            </div>

            <div className="flex flex-col gap-2">
              <Label>{t('rolesView.editor.inheritedRoles')}</Label>
              {inherited.map((r, i) => (
                <div key={i} className="flex items-center gap-2">
                  <Select value={r.role || '__none__'} onValueChange={(v) => setInheritedRole(i, { role: v })}>
                    <SelectTrigger className="flex-[1.2]" data-testid={`inherited-role-select-${i}`}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="__none__" disabled>
                        {t('userManagementView.editor.placeholders.selectRole')}
                      </SelectItem>
                      {withRole(roleNamesByDb.get(r.db) ?? [], r.role).map((n) => (
                        <SelectItem key={n} value={n}>
                          {n}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  <Select value={r.db} onValueChange={(v) => setInheritedRole(i, { db: v })}>
                    <SelectTrigger className="flex-1" data-testid={`inherited-role-db-${i}`}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {(databases.includes(r.db) ? databases : [r.db, ...databases]).map((d) => (
                        <SelectItem key={d} value={d}>
                          {d}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  <Button type="button" variant="ghost" size="icon" className="h-8 w-8 text-destructive hover:text-destructive" onClick={() => setInherited((prev) => prev.filter((_, j) => j !== i))} title={t('rolesView.editor.removeInheritedRole')} data-testid={`remove-inherited-role-${i}`}>
                    <Trash2 size={13} />
                  </Button>
                </div>
              ))}
              <Button type="button" variant="outline" size="sm" className="w-fit text-xs" onClick={() => setInherited((prev) => [...prev, { role: '', db: database }])} data-testid="add-inherited-role-btn">
                <Plus size={12} />
                {t('rolesView.editor.addInheritedRole')}
              </Button>
              {role && <span className="text-[11px] text-muted-foreground">{t('rolesView.editor.savingReplaces')}</span>}
            </div>
          </div>
          <DialogFooter className="border-t border-border px-4 py-3 sm:justify-between">
            <span className="min-w-0 text-[11px] text-destructive" data-testid="role-editor-error">
              {error}
            </span>
            <div className="flex gap-2">
              <Button type="button" variant="outline" onClick={onClose}>
                {t('userManagementView.editor.actions.cancel')}
              </Button>
              <Button type="submit" disabled={saving} data-testid="save-role-btn">
                {role ? t('userManagementView.editor.actions.saveChanges') : t('rolesView.actions.createRole')}
              </Button>
            </div>
          </DialogFooter>
        </form>
      </DraggableDialogContent>
    </Dialog>
  );
};

interface RolesViewProps {
  connectionId: string;
  databases: string[];
  database?: string;
  /** Commands this connection cannot run (a server connection). */
  blockedCommands?: readonly string[];
}

/** The custom roles of one database: list, create, edit and drop them. */
export const RolesView: React.FC<RolesViewProps> = ({ connectionId, databases, database, blockedCommands }) => {
  const { t } = useTranslation('admin');
  const { toast, confirm } = useDialogs();
  const blocked = (command: string) => blockedCommands?.includes(command) ?? false;
  const unavailable = blocked('list_custom_roles');
  const [db, setDb] = useState(database || 'admin');
  const [roles, setRoles] = useState<CustomRole[]>([]);
  const [loading, setLoading] = useState(!unavailable);
  const [error, setError] = useState<string | null>(null);
  const [editor, setEditor] = useState<{ role?: CustomRole } | null>(null);

  // Only the latest request may update the list: a slow reply for a database
  // no longer selected is dropped.
  const latest = useRef(0);
  const refresh = useCallback(async () => {
    if (unavailable) return;
    const request = ++latest.current;
    const current = () => request === latest.current;
    setLoading(true);
    setError(null);
    try {
      const listed = await listCustomRoles(connectionId, db);
      if (current()) setRoles(listed);
    } catch (err: any) {
      if (current()) setError(String(err?.message || err));
    } finally {
      if (current()) setLoading(false);
    }
  }, [connectionId, db, unavailable]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const handleDrop = async (role: CustomRole) => {
    const ok = await confirm({
      title: t('rolesView.confirm.dropTitle'),
      message: t('rolesView.confirm.dropMessage', { role: role.role, database: role.db }),
      confirmLabel: t('rolesView.confirm.dropTitle'),
    });
    if (!ok) return;
    try {
      await dropRole(connectionId, role.db, role.role);
      toast(t('rolesView.toast.dropped', { name: role.role }), 'success');
      refresh();
    } catch (err: any) {
      toast(t('rolesView.toast.dropFailed', { detail: err?.message || err }), 'error');
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col" data-testid="roles-view">
      <div className="flex items-center justify-end gap-2 border-b border-border px-4 py-2">
        <Select value={db} onValueChange={setDb}>
          <SelectTrigger className="h-8 w-[160px] text-xs" data-testid="roles-db-select" title={t('rolesView.database')}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {(databases.includes(db) ? databases : [db, ...databases]).map((d) => (
              <SelectItem key={d} value={d}>
                {d}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <Button type="button" variant="ghost" size="icon" className="h-8 w-8" onClick={refresh} title={t('userManagementView.actions.refresh')} data-testid="refresh-roles-btn">
          <RefreshCw size={13} />
        </Button>
        <Button type="button" size="sm" onClick={() => setEditor({})} disabled={blocked('create_role')} data-testid="create-role-btn">
          <Plus size={12} />
          {t('rolesView.actions.createRole')}
        </Button>
      </div>

      {unavailable ? (
        <div className="flex flex-1 items-center justify-center p-6 text-sm text-muted-foreground">{t('rolesView.notAvailable')}</div>
      ) : loading ? (
        <div className="flex flex-1 items-center justify-center gap-2 text-sm text-muted-foreground">
          <Loader2 size={16} className="animate-spin" />
          {t('rolesView.loading')}
        </div>
      ) : error ? (
        <div className="flex flex-1 items-center justify-center gap-2 p-6 font-mono text-sm text-destructive">
          <AlertCircle size={16} className="flex-shrink-0" />
          <span>{error}</span>
        </div>
      ) : roles.length === 0 ? (
        <div className="flex flex-1 items-center justify-center text-sm text-muted-foreground">{t('rolesView.empty', { database: db })}</div>
      ) : (
        <ScrollArea className="flex-1">
          {roles.map((role) => (
            <div key={role.role} className="border-b border-border px-4 py-2 text-xs" data-testid={`custom-role-${role.role}`}>
              <div className="flex items-center gap-2">
                <KeyRound size={13} className="flex-shrink-0 text-primary" />
                <span className="font-medium text-foreground">{role.role}</span>
                <span className="text-muted-foreground">{role.db}</span>
                <span className="flex-1" />
                <Button type="button" variant="ghost" size="icon" className="h-7 w-7" onClick={() => setEditor({ role })} disabled={blocked('update_role')} title={t('rolesView.actions.editRole')} data-testid={`edit-role-${role.role}`}>
                  <Pencil size={12} />
                </Button>
                <Button type="button" variant="ghost" size="icon" className="h-7 w-7 text-destructive hover:text-destructive" onClick={() => handleDrop(role)} disabled={blocked('drop_role')} title={t('rolesView.actions.dropRole')} data-testid={`drop-role-${role.role}`}>
                  <Trash2 size={12} />
                </Button>
              </div>
              <div className="flex flex-col gap-0.5 pl-5 pt-1 text-muted-foreground">
                {role.privileges.map((p, i) => (
                  <span key={i} className="flex items-center gap-1.5">
                    <ScrollText size={11} className="flex-shrink-0" />
                    <span>{`${resourceLabel(p.resource)}: ${p.actions.join(', ')}`}</span>
                  </span>
                ))}
                {role.roles.length > 0 && (
                  <span className="flex flex-wrap items-center gap-1">
                    {t('rolesView.inherits')}
                    {role.roles.map((r) => (
                      <span key={`${r.role}@${r.db}`} className="rounded bg-muted px-1.5 py-0.5 text-foreground">{`${r.role}@${r.db}`}</span>
                    ))}
                  </span>
                )}
              </div>
            </div>
          ))}
        </ScrollArea>
      )}

      {editor && (
        <RoleEditorModal
          connectionId={connectionId}
          database={editor.role?.db ?? db}
          databases={databases}
          role={editor.role}
          onClose={() => setEditor(null)}
          onSaved={() => {
            setEditor(null);
            refresh();
          }}
        />
      )}
    </div>
  );
};
