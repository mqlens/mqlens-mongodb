# Server mode: connecting through MQLens Server

MQLens can work with a MongoDB deployment directly, or through an
[MQLens Server](https://github.com/mqlens/mqlens-server) that your team runs.
Through a server, the app never sees the deployment's URI or credentials.
Your server account decides which connections you can open and what you may
do on them, and the server records what you do.

The data UI is the same as in local mode: browse, query, aggregate, edit,
manage indexes and users, monitor, export, GridFS and the shell. Each of
these runs on the server instead of from your machine.

## Adding an account

1. Open the connection manager and choose **MQLens Server**.
2. Choose **Add account** and fill in a name for it, then:
   - **Server URL**: `https://` is required. Plain `http://` is accepted only
     for a server on this machine (`localhost`, `127.0.0.1`, `::1`), unless
     you allow it for the account.
   - **Tenant**: the tenant of your server account.
   - **Sign-in method**: **Email and password**, or **Identity provider, in the
     browser** if your server has one set up. Only the first asks for your
     **Email**: with an identity provider, the server says who signed in.
   - **Extra CA certificate**: only needed for a server whose certificate your
     system does not trust.
3. Choose **Sign in**. A password account asks for your password. Otherwise
   your system browser opens at your identity provider, or MQLens asks which
   one first if your tenant has several. **Open browser again** returns you to
   the same sign-in, and **Cancel** ends it. It ends by itself after five
   minutes.

Your password is used to sign in and is never stored. The app keeps a refresh
token in its encrypted vault, so you stay signed in across restarts. A session
from an identity provider ends at the limit your server sets for that provider,
12 hours by default, and you then sign in again.

While the browser is open, the app listens on `127.0.0.1` alone, on a free port,
for the one answer it is waiting for. The sign-in only goes ahead if that answer
carries the `state` your server issued, and the app stops listening once it
arrives or the sign-in ends. Your server exchanges the code, so the app never
holds the provider's client secret.

- **Locking the vault** signs this app out of every server and closes its
  server connections. Unlocking it resumes them without asking for your
  password again.
- **Signing out**, or changing an account's URL, tenant, email or sign-in
  method, ends that account's session on the server.

## Connecting

An account lists only the connections an administrator has granted you. Choose
**Connect** on one. It opens like any other connection and carries a
**Server** badge.

What you may do depends on your role on that connection:

| Role | You can |
| --- | --- |
| `viewer` | Browse, query, aggregate, explain, read schemas and statistics, see server status and the profiling level, export, download GridFS files |
| `operator` | All of the above, plus edit documents and upload or delete GridFS files |
| `admin`, `owner` | All of the above, plus collections, views, databases, indexes and validation; current operations and killing them; the profiler; deployment users and roles; and the shell |

Actions your role does not allow are disabled or hidden. A disabled one says
why: *Your role on this MQLens Server connection does not allow this* when a
different role would allow it (ask your server administrator), or *Not
available on MQLens Server yet* when no role would.

Each server connection also has a connection mode, chosen beside **Connect**:
normal, confirm destructive or read-only, as for a local connection. The
choice is kept with the account and applies every time the connection opens,
on top of what your role allows.

## Not available through a server yet

These are disabled on server connections:

- AI agents over MCP: server connections are never offered to them.
- Granting a role to a deployment user or revoking one, and custom roles
  (the Roles view). Creating, editing and dropping users works, and the
  user editor can still replace a user's whole role set.
- Comparing and syncing collections (Compare With… on a collection).
- Transactions (New Transaction on a database).
- A collation on a query. The Collation control is disabled, and queries
  compare strings the way the collection does.

## How it differs from local mode

Results are meant to match local mode exactly. Exports write the same bytes,
counts and explain plans use the same settings, and documents arrive as BSON,
not as JSON. The known differences:

- **The shell runs the server's mongosh.** Its startup banner says
  `Using Mongosh: on MQLens Server`, because the server does not report its
  mongosh version. If the server ends the shell with an error, the error is
  shown.
- **A multi-line script runs in the tab's live shell.** It runs as one script,
  as it does locally: it is parsed whole, so a syntax error runs none of it,
  and it stops at its first error. `quit()` ends the script, not the shell,
  and `quit(n)` reports no exit code. Being in the live shell, what a script
  declares stays for the next command, and a script holds up the shell while
  it runs. **Stop** ends the shell and starts a fresh one.
- **A script is staged in the temp directory of the server's host.** That
  directory must be writable: a script that cannot be written there does not
  run at all. The file is readable only by the server's user, which every shell
  on that server runs as, and is removed when the script ends; a script ended
  by **Stop** leaves it behind, as mongosh is killed before it can clean up.
- **Ids that are themselves type-wrapper-shaped documents.** An inserted,
  upserted or GridFS file `_id` comes back as Extended JSON. So an `_id` that
  is itself a document like `{"$oid": …}` cannot be told apart from the type
  it imitates.
- **Stored documents with type-wrapper-shaped keys.** A sub-document such as
  `{"$numberLong": "7", "other": 1}` reads back exactly as stored, through a
  server as locally. JSON cannot show it apart from the type it imitates, so a
  document holding one cannot be edited as JSON in either mode; use the shell.
- **Auditing happens twice.** Your app's activity log records the operation,
  and so does the server's audit log.

## Versions

The app and the server agree on an API version when you connect. If they have
none in common, connecting fails and tells you which side to update:
**Update MQLens Server** or **Update this app**.

Watching change streams needs a server that speaks API version 4. On an older
server, Watch stays disabled and says to update the server. As in local mode,
the deployment must be a replica set or a sharded cluster.

Copying a collection or a database works between any two connections, local or
through a server, in either direction. It needs a server that speaks API
version 5. The documents pass through this app, as a local copy does, and a
server target needs a role that can write to it, and change its structure when
the copy overwrites, copies indexes or recreates views. Indexes keep every
option they have.

Importing a file and generating test data work on a server connection too,
with a role that can write and a server that speaks API version 5. The file is
read by this app and its documents are written through the server; the skip,
update and abort modes behave as they do locally, with one exception. Update
mode replaces a document through the server as Extended JSON, so it refuses to
replace one with a sub-document whose field names look like an Extended JSON
type (`$numberLong`, `$date`, `$oid` and the like), which a BSON file can hold.
Import such a file in update mode on a direct connection.

Dumps and restores run on the server, which has the MongoDB Database Tools; this
app does not need them. They need a server that speaks API version 8.

- **A dump** runs `mongodump` on the server as a task. The app follows it in
  Tasks, then fetches it into the archive file or folder you chose (a folder
  gets each database's files, as `mongodump --out` writes them) and deletes
  the server's copy. It needs a role that can read; a whole-server dump, or one
  with users and roles or the oplog, needs admin.
- **A restore** uploads the archive, or the folder's files, to the server, then
  runs `mongorestore` there. When you pick collections, only their files are
  uploaded. It needs a role that can change the deployment's structure;
  restoring users and roles (which restores that whole database) or replaying
  the oplog needs admin.
- **Cancelling** in Tasks cancels the server's task too. If the app loses track
  of a task while it runs, the server finishes it and removes it a day later.
- There is no command preview: the command runs on the server, with paths of
  its own.

## When something fails

Errors from the server end with `(MQLens Server correlation id: …)`. Give that
id to your server administrator: it finds the request in the server's logs.
