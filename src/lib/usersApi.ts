import { invoke } from '@tauri-apps/api/core';

export interface RoleSpec {
  role: string;
  db: string;
}

export interface MongoUser {
  user: string;
  db: string;
  roles: RoleSpec[];
  mechanisms: string[];
}

export interface RoleInfo {
  role: string;
  db: string;
  isBuiltin: boolean;
}

/** List users of one database, or of all databases when `database` is omitted. */
export const listUsers = (id: string, database?: string) =>
  invoke<MongoUser[]>('list_users', { id, database: database ?? null });

export const createUser = (id: string, database: string, username: string, password: string, roles: RoleSpec[]) =>
  invoke<void>('create_user', { id, database, username, password, roles });

/** Pass `password` and/or `roles`; `null` leaves that aspect unchanged. */
export const updateUser = (
  id: string,
  database: string,
  username: string,
  password: string | null,
  roles: RoleSpec[] | null
) => invoke<void>('update_user', { id, database, username, password, roles });

export const dropUser = (id: string, database: string, username: string) =>
  invoke<void>('drop_user', { id, database, username });

export const listRoles = (id: string, database: string) =>
  invoke<RoleInfo[]>('list_roles', { id, database });

/** Add roles to a user, keeping the ones it has. */
export const grantRoles = (id: string, database: string, username: string, roles: RoleSpec[]) =>
  invoke<void>('grant_roles', { id, database, username, roles });

/** Take roles from a user, leaving the rest. */
export const revokeRoles = (id: string, database: string, username: string, roles: RoleSpec[]) =>
  invoke<void>('revoke_roles', { id, database, username, roles });

/** A privilege's resource is kept as MongoDB sent it: `{db, collection}`, `{cluster: true}`, or another kind. */
export interface Privilege {
  resource: Record<string, unknown>;
  actions: string[];
}

export interface CustomRole {
  role: string;
  db: string;
  privileges: Privilege[];
  /** The roles it inherits from. */
  roles: RoleSpec[];
}

export const listCustomRoles = (id: string, database: string) =>
  invoke<CustomRole[]>('list_custom_roles', { id, database });

export const createRole = (id: string, database: string, role: string, privileges: Privilege[], roles: RoleSpec[]) =>
  invoke<void>('create_role', { id, database, role, privileges, roles });

/** Replaces the role's privileges and inherited roles with the ones given. */
export const updateRole = (id: string, database: string, role: string, privileges: Privilege[], roles: RoleSpec[]) =>
  invoke<void>('update_role', { id, database, role, privileges, roles });

export const dropRole = (id: string, database: string, role: string) =>
  invoke<void>('drop_role', { id, database, role });
