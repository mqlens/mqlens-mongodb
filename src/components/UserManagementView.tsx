import React, { useCallback, useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  Users,
  User,
  RefreshCw,
  Plus,
  Pencil,
  Trash2,
  Loader2,
  AlertCircle,
  X,
  ChevronRight,
  ScrollText,
  ShieldCheck,
  KeyRound,
} from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Dialog,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { DraggableDialogContent } from '@/components/ui/draggable-dialog-content';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { ScrollArea } from '@/components/ui/scroll-area';
import { cn } from '@/lib/utils';
import { ContextMenu, type ContextMenuItem } from './ContextMenu';
import { PasswordInput } from './PasswordInput';
import { useTranslation } from 'react-i18next';
import { useDialogs } from './dialogs/DialogProvider';
import { useEscapeClose } from '../lib/useEscapeClose';
import {
  listUsers,
  createUser,
  updateUser,
  dropUser,
  listRoles,
  grantRoles,
  revokeRoles,
  type MongoUser,
  type RoleInfo,
  type RoleSpec,
} from '../lib/usersApi';
import { RolesView } from './RolesView';

const ALL_DBS = '__all__';
const ALL_ROLES = '__all__';
const roleKey = (r: RoleSpec) => `${r.role}@${r.db}`;

interface UserManagementViewProps {
  connectionId: string;
  database?: string;
  /** Commands this connection cannot run (a server connection); their actions are disabled. */
  blockedCommands?: readonly string[];
}

interface EditorState {
  mode: 'create' | 'edit';
  user?: MongoUser;
}

const withValue = (options: string[], value: string): string[] =>
  value && !options.includes(value) ? [value, ...options] : options;

interface UserEditorModalProps {
  connectionId: string;
  editor: EditorState;
  databases: string[];
  onClose: () => void;
  onSaved: () => void;
}

const UserEditorModal: React.FC<UserEditorModalProps> = ({
  connectionId,
  editor,
  databases,
  onClose,
  onSaved,
}) => {
  const { toast } = useDialogs();
  const { t } = useTranslation('admin');
  const isEdit = editor.mode === 'edit';
  const [username, setUsername] = useState(editor.user?.user ?? '');
  const [authDb, setAuthDb] = useState(
    editor.user?.db ?? (databases.includes('admin') ? 'admin' : databases[0] || 'admin')
  );
  const [password, setPassword] = useState('');
  const [roles, setRoles] = useState<RoleSpec[]>(
    editor.user?.roles?.length ? editor.user.roles.map((r) => ({ ...r })) : []
  );
  const [roleNames, setRoleNames] = useState<string[]>([]);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEscapeClose(true, onClose);

  useEffect(() => {
    let cancelled = false;
    listRoles(connectionId, authDb || 'admin')
      .then((rs) => {
        if (cancelled) return;
        setRoleNames([...new Set(rs.map((r) => r.role))]);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [connectionId, authDb]);

  const dbOptions = withValue(databases, authDb);

  const setRole = (idx: number, updates: Partial<RoleSpec>) =>
    setRoles((prev) => prev.map((r, i) => (i === idx ? { ...r, ...updates } : r)));

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    const name = username.trim();
    if (!name) {
      setError(t('userManagementView.editor.errors.usernameRequired'));
      return;
    }
    if (!isEdit && !password) {
      setError(t('userManagementView.editor.errors.passwordRequired'));
      return;
    }
    const cleanRoles = roles.map((r) => ({ role: r.role.trim(), db: r.db.trim() }));
    if (cleanRoles.some((r) => !r.role || !r.db)) {
      setError(t('userManagementView.editor.errors.roleAndDbRequired'));
      return;
    }
    setSaving(true);
    try {
      if (isEdit) {
        await updateUser(connectionId, authDb, name, password || null, cleanRoles);
        toast(t('common:toast.userUpdated', { name }), 'success');
      } else {
        await createUser(connectionId, authDb, name, password, cleanRoles);
        toast(t('common:toast.userCreated', { name }), 'success');
      }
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
        resetKey={editor}
        defaultWidth={540}
        defaultHeight={560}
        minWidth={420}
        minHeight={360}
        hideClose
        className="flex min-h-0 flex-col gap-0 p-0"
        data-testid="user-editor-modal"
        onPointerDownOutside={(e) => e.preventDefault()}
        onInteractOutside={(e) => e.preventDefault()}
        onEscapeKeyDown={(e) => {
          e.preventDefault();
          onClose();
        }}
      >
        <DialogHeader
          data-dialog-drag-handle
          className="flex cursor-grab flex-row items-center justify-between border-b border-border px-4 py-3 active:cursor-grabbing"
        >
          <DialogTitle className="flex items-center gap-2 text-sm">
            <User size={14} className="text-primary" />
            {isEdit ? t('userManagementView.editor.titleEdit', { user: editor.user?.user }) : t('userManagementView.editor.titleNew')}
          </DialogTitle>
          <Button type="button" variant="ghost" size="icon" className="h-7 w-7" onClick={onClose} aria-label={t('userManagementView.editor.closeAriaLabel')} data-testid="close-user-editor">
            <X size={13} />
          </Button>
        </DialogHeader>

        <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col">
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-4">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="user-name-input">{t('userManagementView.editor.labels.username')}</Label>
              <Input
                id="user-name-input"
                type="text"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                placeholder={t('userManagementView.editor.placeholders.username')}
                disabled={isEdit}
                required
                data-testid="user-name-input"
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="user-password-input">{isEdit ? t('userManagementView.editor.labels.newPassword') : t('userManagementView.editor.labels.password')}</Label>
              <PasswordInput
                id="user-password-input"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder={isEdit ? t('userManagementView.editor.placeholders.passwordKeepCurrent') : t('userManagementView.editor.placeholders.password')}
                required={!isEdit}
                data-testid="user-password-input"
              />
              {!isEdit && <span className="text-[11px] text-muted-foreground">{t('userManagementView.editor.hints.passwordRequired')}</span>}
            </div>

            <div className="flex flex-col gap-1.5">
              <Label>{t('userManagementView.editor.labels.authDatabase')}</Label>
              <Select value={authDb} onValueChange={setAuthDb} disabled={isEdit}>
                <SelectTrigger data-testid="user-authdb-input">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {dbOptions.map((d) => (
                    <SelectItem key={d} value={d}>
                      {d}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <span className="text-[11px] text-muted-foreground">{t('userManagementView.editor.hints.authDatabaseExplain')}</span>
            </div>

            <div className="flex flex-col gap-2">
              <Label>{t('userManagementView.editor.labels.roles')}</Label>
              {roles.length > 0 && (
                <div className="flex max-h-[170px] flex-col gap-2 overflow-y-auto pr-1">
                  {roles.map((rule, idx) => (
                    <div key={idx} className="flex items-center gap-2" data-testid={`role-row-${idx}`}>
                      <Select value={rule.role || '__none__'} onValueChange={(v) => setRole(idx, { role: v === '__none__' ? '' : v })}>
                        <SelectTrigger className="flex-[1.2]" data-testid={`role-select-${idx}`}>
                          <SelectValue placeholder={t('userManagementView.editor.placeholders.selectRole')} />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="__none__" disabled>
                            {t('userManagementView.editor.placeholders.selectRole')}
                          </SelectItem>
                          {withValue(roleNames, rule.role).map((r) => (
                            <SelectItem key={r} value={r}>
                              {r}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                      <Select value={rule.db} onValueChange={(v) => setRole(idx, { db: v })}>
                        <SelectTrigger className="flex-1" data-testid={`role-db-select-${idx}`}>
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          {withValue(databases, rule.db).map((d) => (
                            <SelectItem key={d} value={d}>
                              {d}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        className="h-8 w-8 text-destructive hover:text-destructive"
                        onClick={() => setRoles((prev) => prev.filter((_, i) => i !== idx))}
                        title={t('userManagementView.editor.actions.revokeRole')}
                        data-testid={`revoke-role-${idx}`}
                      >
                        <Trash2 size={13} />
                      </Button>
                    </div>
                  ))}
                </div>
              )}
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="w-fit text-xs"
                onClick={() => setRoles((prev) => [...prev, { role: '', db: authDb }])}
                data-testid="add-role-btn"
              >
                <Plus size={12} />
                {t('userManagementView.editor.actions.grantRole')}
              </Button>
              {isEdit && (
                <span className="text-[11px] text-muted-foreground">
                  {t('userManagementView.editor.hints.savingReplacesRoles')}
                </span>
              )}
            </div>
          </div>

          <DialogFooter className="border-t border-border px-4 py-3 sm:justify-between">
            <span className="min-w-0 text-[11px] text-destructive" data-testid="user-editor-error">
              {error}
            </span>
            <div className="flex gap-2">
              <Button type="button" variant="outline" onClick={onClose}>
                {t('userManagementView.editor.actions.cancel')}
              </Button>
              <Button type="submit" disabled={saving} data-testid="save-user-btn">
                {saving ? t('userManagementView.editor.actions.saving') : isEdit ? t('userManagementView.editor.actions.saveChanges') : t('userManagementView.editor.actions.addUser')}
              </Button>
            </div>
          </DialogFooter>
        </form>
      </DraggableDialogContent>
    </Dialog>
  );
};

interface GrantRoleDialogProps {
  connectionId: string;
  user: MongoUser;
  databases: string[];
  onClose: () => void;
  onGranted: () => void;
}

/** Add one role to a user: a built-in or custom role of the chosen database. */
const GrantRoleDialog: React.FC<GrantRoleDialogProps> = ({ connectionId, user, databases, onClose, onGranted }) => {
  const { toast } = useDialogs();
  const { t } = useTranslation('admin');
  const [roleDb, setRoleDb] = useState(user.db);
  const [role, setRole] = useState('');
  /** The roles of `roleDb`; null while they load or when they could not be read. */
  const [options, setOptions] = useState<RoleInfo[] | null>(null);
  const [lookupError, setLookupError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEscapeClose(true, onClose);

  useEffect(() => {
    let cancelled = false;
    setOptions(null);
    setLookupError(null);
    listRoles(connectionId, roleDb)
      .then((rs) => {
        if (!cancelled) setOptions(rs);
      })
      .catch((err: any) => {
        if (!cancelled) setLookupError(String(err?.message || err));
      });
    return () => {
      cancelled = true;
    };
  }, [connectionId, roleDb]);

  const grant = async () => {
    setError(null);
    if (!role) {
      setError(t('userManagementView.grant.roleRequired'));
      return;
    }
    setSaving(true);
    try {
      await grantRoles(connectionId, user.db, user.user, [{ role, db: roleDb }]);
      toast(t('userManagementView.toast.granted', { role: roleKey({ role, db: roleDb }), user: user.user }), 'success');
      onGranted();
    } catch (err: any) {
      setError(String(err?.message || err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog open onOpenChange={() => {}}>
      <DraggableDialogContent
        resetKey={user}
        defaultWidth={420}
        defaultHeight={300}
        minWidth={360}
        minHeight={260}
        hideClose
        className="flex min-h-0 flex-col gap-0 p-0"
        data-testid="grant-role-dialog"
        onPointerDownOutside={(e) => e.preventDefault()}
        onInteractOutside={(e) => e.preventDefault()}
      >
        <DialogHeader data-dialog-drag-handle className="flex cursor-grab flex-row items-center border-b border-border px-4 py-3 active:cursor-grabbing">
          <DialogTitle className="flex items-center gap-2 text-sm">
            <KeyRound size={14} className="text-primary" />
            {t('userManagementView.grant.title', { user: user.user })}
          </DialogTitle>
        </DialogHeader>
        <div className="flex flex-1 flex-col gap-3 p-4">
          <div className="flex flex-col gap-1.5">
            <Label>{t('userManagementView.grant.database')}</Label>
            <Select
              value={roleDb}
              onValueChange={(db) => {
                setRoleDb(db);
                setRole('');
                setError(null);
              }}
            >
              <SelectTrigger data-testid="grant-role-db-select">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {withValue(databases, roleDb).map((d) => (
                  <SelectItem key={d} value={d}>
                    {d}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
          <div className="flex flex-col gap-1.5">
            <Label>{t('userManagementView.grant.role')}</Label>
            <Select value={role || '__none__'} onValueChange={setRole} disabled={!options}>
              <SelectTrigger data-testid="grant-role-select">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="__none__" disabled>
                  {t('userManagementView.editor.placeholders.selectRole')}
                </SelectItem>
                {(options ?? []).map((r) => (
                  <SelectItem key={r.role} value={r.role}>
                    {r.isBuiltin ? r.role : t('userManagementView.grant.custom', { role: r.role })}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        </div>
        <DialogFooter className="border-t border-border px-4 py-3 sm:justify-between">
          <span className="min-w-0 text-[11px] text-destructive">{error ?? lookupError}</span>
          <div className="flex gap-2">
            <Button type="button" variant="outline" onClick={onClose} data-testid="grant-role-cancel">
              {t('userManagementView.editor.actions.cancel')}
            </Button>
            <Button type="button" onClick={grant} disabled={saving} data-testid="grant-role-confirm">
              {t('userManagementView.grant.confirm')}
            </Button>
          </div>
        </DialogFooter>
      </DraggableDialogContent>
    </Dialog>
  );
};

export const UserManagementView: React.FC<UserManagementViewProps> = ({ connectionId, database, blockedCommands }) => {
  const blocked = (command: string) => blockedCommands?.includes(command) ?? false;
  const { toast, confirm } = useDialogs();
  const { t } = useTranslation('admin');
  const [users, setUsers] = useState<MongoUser[]>([]);
  const [databases, setDatabases] = useState<string[]>([]);
  const [scope, setScope] = useState<string>(database || ALL_DBS);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [editor, setEditor] = useState<EditorState | null>(null);
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [menu, setMenu] = useState<{ x: number; y: number; user: MongoUser | null } | null>(null);
  const [roleFilter, setRoleFilter] = useState(ALL_ROLES);
  const [granting, setGranting] = useState<MongoUser | null>(null);
  const [view, setView] = useState<'users' | 'roles'>('users');

  const heldRoles = [...new Set(users.flatMap((u) => u.roles.map(roleKey)))].sort();
  const shown = roleFilter === ALL_ROLES ? users : users.filter((u) => u.roles.some((r) => roleKey(r) === roleFilter));

  const userKey = (u: MongoUser) => `${u.db}.${u.user}`;

  const toggleExpanded = (key: string) =>
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });

  useEffect(() => {
    if (database) setScope(database);
  }, [database]);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError(null);
    setHint(null);
    try {
      if (scope === ALL_DBS) {
        try {
          setUsers(await listUsers(connectionId));
        } catch {
          const dbs = await invoke<string[]>('list_databases', { id: connectionId });
          const results = await Promise.allSettled(dbs.map((db) => listUsers(connectionId, db)));
          setUsers(results.flatMap((r) => (r.status === 'fulfilled' ? r.value : [])));
          setHint(t('userManagementView.hint.notAuthorizedAllDbs'));
        }
      } else {
        setUsers(await listUsers(connectionId, scope));
      }
    } catch (err: any) {
      setError(String(err?.message || err));
    } finally {
      setLoading(false);
    }
  }, [connectionId, scope, t]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  useEffect(() => {
    let cancelled = false;
    invoke<string[]>('list_databases', { id: connectionId })
      .then((dbs) => {
        if (!cancelled) setDatabases(dbs);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [connectionId]);

  const handleDrop = async (user: MongoUser) => {
    const ok = await confirm({
      title: t('userManagementView.confirm.dropTitle'),
      message: t('userManagementView.confirm.dropMessage', { user: user.user, database: user.db }),
      confirmLabel: t('userManagementView.confirm.dropConfirmLabel'),
    });
    if (!ok) return;
    try {
      await dropUser(connectionId, user.db, user.user);
      toast(t('common:toast.userDropped', { name: user.user }), 'success');
      refresh();
    } catch (err: any) {
      toast(t('common:toast.failedToDropUser', { detail: err?.message || err }), 'error');
    }
  };

  const handleRevoke = async (user: MongoUser, role: RoleSpec) => {
    const ok = await confirm({
      title: t('userManagementView.confirm.revokeTitle'),
      message: t('userManagementView.confirm.revokeMessage', { role: roleKey(role), user: user.user }),
      confirmLabel: t('userManagementView.confirm.revokeConfirmLabel'),
    });
    if (!ok) return;
    try {
      await revokeRoles(connectionId, user.db, user.user, [role]);
      toast(t('userManagementView.toast.revoked', { role: roleKey(role), user: user.user }), 'success');
      refresh();
    } catch (err: any) {
      toast(t('userManagementView.toast.revokeFailed', { detail: err?.message || err }), 'error');
    }
  };

  return (
    <div className="flex h-full flex-col overflow-hidden" data-testid="user-management-view">
      <div className="flex items-center justify-between border-b border-border px-4 py-3">
        <div className="flex items-center gap-2 text-sm font-semibold text-foreground">
          <Users size={14} className="text-primary" />
          <span>{t('userManagementView.title')}</span>
          <div className="ml-2 flex rounded-md border border-border p-0.5 text-xs font-normal">
            {(['users', 'roles'] as const).map((v) => (
              <button
                key={v}
                type="button"
                className={cn('rounded px-2 py-0.5', view === v ? 'bg-accent text-foreground' : 'text-muted-foreground hover:text-foreground')}
                onClick={() => setView(v)}
                data-testid={`user-view-${v}`}
              >
                {v === 'users' ? t('userManagementView.labels.viewUsers') : t('userManagementView.labels.viewRoles')}
              </button>
            ))}
          </div>
        </div>
        <div className={cn('flex items-center gap-2', view === 'roles' && 'hidden')}>
          <Select value={roleFilter} onValueChange={setRoleFilter}>
            <SelectTrigger className="h-8 w-[180px] text-xs" data-testid="user-role-filter" title={t('userManagementView.labels.roleFilter')}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={ALL_ROLES}>{t('userManagementView.labels.allRoles')}</SelectItem>
              {withValue(heldRoles, roleFilter === ALL_ROLES ? '' : roleFilter).map((r) => (
                <SelectItem key={r} value={r}>
                  {r}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Select value={scope} onValueChange={setScope}>
            <SelectTrigger className="h-8 w-[160px] text-xs" data-testid="user-db-scope" title={t('userManagementView.labels.databaseScope')}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={ALL_DBS}>{t('userManagementView.labels.allDatabases')}</SelectItem>
              {withValue(databases, scope === ALL_DBS ? '' : scope).map((d) => (
                <SelectItem key={d} value={d}>
                  {d}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Button type="button" variant="ghost" size="icon" className="h-8 w-8" onClick={refresh} title={t('userManagementView.actions.refresh')} data-testid="refresh-users-btn">
            <RefreshCw size={13} />
          </Button>
          <Button type="button" size="sm" onClick={() => setEditor({ mode: 'create' })} disabled={blocked('create_user')} data-testid="create-user-btn">
            <Plus size={12} />
            {t('userManagementView.actions.createUser')}
          </Button>
        </div>
      </div>

      {view === 'roles' ? (
        <RolesView
          connectionId={connectionId}
          databases={databases}
          database={scope === ALL_DBS ? undefined : scope}
          blockedCommands={blockedCommands}
        />
      ) : (
      <>
      {hint && (
        <div className="border-b border-border px-4 py-2 text-[11px] text-warning">{hint}</div>
      )}

      {loading ? (
        <div className="flex h-full items-center justify-center gap-2 text-sm text-muted-foreground">
          <Loader2 size={16} className="animate-spin" />
          {t('userManagementView.loading')}
        </div>
      ) : error ? (
        <div className="flex h-full items-center justify-center p-6">
          <div className="flex items-center gap-2 font-mono text-sm text-destructive">
            <AlertCircle size={16} className="flex-shrink-0" />
            <span>{error}</span>
          </div>
        </div>
      ) : shown.length === 0 ? (
        <div
          className="flex h-full flex-col items-center justify-center gap-2 text-sm text-muted-foreground"
          onContextMenu={(e) => {
            e.preventDefault();
            setMenu({ x: e.clientX, y: e.clientY, user: null });
          }}
        >
          <ShieldCheck size={24} className="opacity-50" />
          <span>
            {roleFilter !== ALL_ROLES
              ? t('userManagementView.empty.noUsersWithRole', { role: roleFilter })
              : scope !== ALL_DBS
                ? t('userManagementView.empty.noUsersInScope', { scope })
                : t('userManagementView.empty.noUsers')}
          </span>
        </div>
      ) : (
        <ScrollArea className="flex-1" data-testid="users-tree">
          <div
            onContextMenu={(e) => {
              e.preventDefault();
              setMenu({ x: e.clientX, y: e.clientY, user: null });
            }}
          >
            <div className="grid grid-cols-[1.2fr_1fr_1fr] gap-2 border-b border-border bg-muted/50 px-4 py-2 text-[11px] font-medium uppercase tracking-wide text-muted-foreground">
              <span>{t('userManagementView.labels.columnUser')}</span>
              <span>{t('userManagementView.labels.columnDatabase')}</span>
              <span>{t('userManagementView.labels.columnAuthMechanism')}</span>
            </div>
            {shown.map((u) => {
              const key = userKey(u);
              const isOpen = expanded.has(key);
              return (
                <div key={key} className="border-b border-border">
                  <div
                    className="grid cursor-pointer grid-cols-[1.2fr_1fr_1fr] gap-2 px-4 py-2 text-xs hover:bg-accent/50"
                    data-testid={`user-row-${key}`}
                    onClick={() => toggleExpanded(key)}
                    onDoubleClick={() => setEditor({ mode: 'edit', user: u })}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      setMenu({ x: e.clientX, y: e.clientY, user: u });
                    }}
                  >
                    <span className="flex items-center gap-1.5 truncate">
                      <ChevronRight size={12} className={cn('flex-shrink-0 transition-transform', isOpen && 'rotate-90')} />
                      <User size={13} className="flex-shrink-0 text-primary" />
                      <span className="truncate font-medium text-foreground">{u.user}</span>
                    </span>
                    <span className="truncate text-muted-foreground">{u.db}</span>
                    <span className="truncate text-muted-foreground">{u.mechanisms.join(', ') || '—'}</span>
                  </div>
                  {isOpen && (
                    <div className="border-t border-border bg-muted/20 px-4 py-1">
                      {u.roles.length === 0 ? (
                        <div className="py-2 pl-6 text-xs italic text-muted-foreground">{t('userManagementView.labels.noRolesGranted')}</div>
                      ) : (
                        u.roles.map((r, i) => (
                          <div key={i} className="group flex items-center gap-2 py-1 pl-6 text-xs text-foreground">
                            <ScrollText size={12} className="flex-shrink-0 text-muted-foreground" />
                            <span>{roleKey(r)}</span>
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon"
                              className="h-6 w-6 text-destructive hover:text-destructive"
                              onClick={() => handleRevoke(u, r)}
                              disabled={blocked('revoke_roles')}
                              title={t('userManagementView.actions.revokeRole')}
                              data-testid={`revoke-role-${key}-${i}`}
                            >
                              <X size={12} />
                            </Button>
                          </div>
                        ))
                      )}
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        className="my-1 ml-5 h-7 text-xs"
                        onClick={() => setGranting(u)}
                        disabled={blocked('grant_roles')}
                        data-testid={`grant-role-${key}`}
                      >
                        <Plus size={12} />
                        {t('userManagementView.actions.grantRole')}
                      </Button>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </ScrollArea>
      )}
      </>
      )}

      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          onClose={() => setMenu(null)}
          items={
            [
              ...(menu.user
                ? [
                    {
                      label: t('userManagementView.actions.editUser'),
                      icon: <Pencil size={12} />,
                      onClick: () => setEditor({ mode: 'edit', user: menu.user! }),
                      disabled: blocked('update_user'),
                    },
                    {
                      label: t('userManagementView.actions.dropUser'),
                      icon: <Trash2 size={12} />,
                      danger: true,
                      onClick: () => handleDrop(menu.user!),
                      disabled: blocked('drop_user'),
                    },
                  ]
                : []),
              {
                label: t('userManagementView.actions.createUser'),
                icon: <Plus size={12} />,
                separatorBefore: !!menu.user,
                onClick: () => setEditor({ mode: 'create' }),
                disabled: blocked('create_user'),
              },
              { label: t('userManagementView.actions.refresh'), icon: <RefreshCw size={12} />, onClick: refresh },
            ] as ContextMenuItem[]
          }
        />
      )}

      {granting && (
        <GrantRoleDialog
          connectionId={connectionId}
          user={granting}
          databases={databases}
          onClose={() => setGranting(null)}
          onGranted={() => {
            setGranting(null);
            refresh();
          }}
        />
      )}

      {editor && (
        <UserEditorModal
          connectionId={connectionId}
          editor={editor}
          databases={databases}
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
