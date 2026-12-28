# MQLens Roadmap

> **Live board:** [MQLens Roadmap (GitHub Project)](https://github.com/orgs/mqlens/projects/2)  
> **Milestones:** [github.com/mqlens/mqlens-mongodb/milestones](https://github.com/mqlens/mqlens-mongodb/milestones)

Current stable release: **[v0.23.1](https://github.com/mqlens/mqlens-mongodb/releases/latest)** (shipped Dec 21, 2026)

## v1.0.0 — Tuesday, January 26, 2027

1.0 is about the first hour a new user spends with MQLens and about closing the last competitive parity gaps. Most of the parity list has already shipped: change streams, i18n, roles, document diff, MONGODB-OIDC browser login, the aggregation builder and keep-alive tabs. What remains is four parity features, making the app easy to start with and solid under load, and the launch.

**Scope.** The six tracks below are everything 1.0 needs. Everything in [Deferred to v1.1](#deferred-to-v11) stays out.

### Dates

| Date | Milestone |
|------|-----------|
| Mon Dec 28 – Fri Jan 15 | Build: tracks 1–5 land on `dev` |
| **Fri Jan 15** | **Feature freeze.** After this, only fixes merge to `dev` |
| **Tue Jan 19** | **Release candidate** cut to the dev channel |
| Jan 19 – Jan 25 | RC soak: run the RC as the daily driver, fix only release blockers, prepare launch assets |
| **Tue Jan 26** | **v1.0.0**: merge `dev` into `main`, publish, announce |

### Track 1: Hardening ([#194](https://github.com/mqlens/mqlens-mongodb/issues/194))

- **Bug triage.** Every open bug is fixed or labelled as deferred. Open now: [#327](https://github.com/mqlens/mqlens-mongodb/issues/327) (Cosmos DB collections, waiting on the reporter), [#361](https://github.com/mqlens/mqlens-mongodb/issues/361) (flaky CI test), [#230](https://github.com/mqlens/mqlens-mongodb/issues/230) (MongoDB 3.4, deferred with [#232](https://github.com/mqlens/mqlens-mongodb/issues/232)).
- **Performance.** Large collections, huge documents, slow networks.
- **Accessibility.** Keyboard navigation and screen-reader labels.
- **Upgrade path.** Settings, vault and saved queries from v0.9 onwards open cleanly, and the updater moves stable → RC → stable.
- **Docs.** README, install guides and the shortcuts reference match the app.

### Track 2: First connection

| Issue | Title |
|-------|-------|
| [#365](https://github.com/mqlens/mqlens-mongodb/issues/365) | Make the connection string the default path for a new connection |
| [#366](https://github.com/mqlens/mqlens-mongodb/issues/366) | Make each connection-failure hint a one-click fix |
| [#367](https://github.com/mqlens/mqlens-mongodb/issues/367) | Offer the MongoDB already running on this machine |
| [#368](https://github.com/mqlens/mqlens-mongodb/issues/368) | Collapse the connection editor's six tabs for the common case |

### Track 3: MONGODB-OIDC in the MongoDB Database Tools

| Issue | Title |
|-------|-------|
| [#432](https://github.com/mqlens/mqlens-mongodb/issues/432) | Support MONGODB-OIDC browser login in export/import (dump, restore, import, export) |

### Track 4: User-reported bugs

| Issue | Title |
|-------|-------|
| [#260](https://github.com/mqlens/mqlens-mongodb/issues/260) | The query section height is locked and cannot show multi-line queries |
| [#327](https://github.com/mqlens/mqlens-mongodb/issues/327) | Azure Cosmos DB connection fails to load collections (needs the reporter's details) |

### Track 5: Parity features

| Issue | Title |
|-------|-------|
| [#210](https://github.com/mqlens/mqlens-mongodb/issues/210) | Geospatial map view: visualize GeoJSON / 2dsphere data on a map |
| [#212](https://github.com/mqlens/mqlens-mongodb/issues/212) | Data compare & sync between collections/clusters |
| [#213](https://github.com/mqlens/mqlens-mongodb/issues/213) | Multi-document transaction runner (commit/rollback) |
| [#214](https://github.com/mqlens/mqlens-mongodb/issues/214) | Collation as a first-class query & index option |

### Track 6: Launch ([#195](https://github.com/mqlens/mqlens-mongodb/issues/195))

Screenshots, a website refresh (feature grid and comparison table for everything shipped since v0.9, including the track 5 features), demo GIFs (change streams, multi-panel, MCP server, map view, compare and sync), and the announcement. Prepared during the RC soak, published on Jan 26.

### Risks to the date

- **The window is three weeks, over the new year, and track 5 is four new features.** Compare and sync (#212) is the largest single item: it needs a diff engine across collections or clusters, a review screen and a safe write path. The map view (#210) and transactions (#213) are each a new view; collation (#214) touches every query and index form. Tracks 2 and 3 are the next largest.
- **Proposed: the date holds and the scope gives way** (to be confirmed). Any track 2, 3 or 5 item that is not on `dev` by Jan 15 would move to 1.1, and 1.0 would still ship on Jan 26.
- **New features shorten hardening.** Track 1's performance and accessibility passes also have to cover the track 5 features, in the same window.
- **The performance and accessibility passes are open-ended.** They are time-boxed: what they find before the freeze is fixed, the rest is filed for 1.1.
- **#327 depends on the reporter.** Without their details by Jan 15 it is deferred, not a blocker.
- **The RC soak is one week.** A release blocker found after Jan 22 moves the date rather than shipping a rushed fix.

## Deferred to v1.1

Not launch blockers. Each stays open in its milestone.

| Issue | Title |
|-------|-------|
| [#192](https://github.com/mqlens/mqlens-mongodb/issues/192) | Atlas Search & Vector Search: index management + stage autocomplete |
| [#232](https://github.com/mqlens/mqlens-mongodb/issues/232) | Support legacy MongoDB servers (3.4–4.0) via a legacy wire protocol path |
| [#437](https://github.com/mqlens/mqlens-mongodb/issues/437) | MONGODB-OIDC workload (machine) authentication: Azure, GCP, Kubernetes |
| [#438](https://github.com/mqlens/mqlens-mongodb/issues/438) | MONGODB-OIDC: confidential-client app registrations |
| [#363](https://github.com/mqlens/mqlens-mongodb/issues/363) | Reset the master password with Touch ID / Windows Hello |
| [#356](https://github.com/mqlens/mqlens-mongodb/issues/356) | Multiple named workspaces |
| [#252](https://github.com/mqlens/mqlens-mongodb/issues/252) | More UI languages (Chinese has shipped; Japanese, French and others remain) |
| [#385](https://github.com/mqlens/mqlens-mongodb/issues/385) | Pin the data-generation RNG for cross-version seed reproducibility |
| [#193](https://github.com/mqlens/mqlens-mongodb/issues/193) | Website: free SEO tool pages |

## Shipped — v0.15.0 to v0.23.1 (Jul 31 – Dec 21, 2026)

Highlights include i18n (German and Chinese), the change stream live tail, the audit and activity log, MONGODB-OIDC browser login, keep-alive tabs, roles and privileges management, and server mode. Details are in the [release notes](https://github.com/mqlens/mqlens-mongodb/releases).

## Shipped — v0.14.0 (Jul 24, 2026)

Multiple tabs per collection: [release notes](https://github.com/mqlens/mqlens-mongodb/releases/tag/mqlens-v0.14.0)

| Issue | Title |
|-------|-------|
| [#206](https://github.com/mqlens/mqlens-mongodb/issues/206) | Multiple tabs per collection — Open in New Tab, double-click, Duplicate Tab; refresh-all duplicates; horizontal tab-strip scroll |

## Shipped — v0.13.0 (Jul 21, 2026)

Workspace & extensibility, plus production-safety wins: [release notes](https://github.com/mqlens/mqlens-mongodb/releases/tag/mqlens-v0.13.0)

| Issue | Title |
|-------|-------|
| [#97](https://github.com/mqlens/mqlens-mongodb/issues/97) | Multi-panel workspace / detachable tabs |
| [#98](https://github.com/mqlens/mqlens-mongodb/issues/98) | MCP server (expose MQLens as AI tools) |
| [#91](https://github.com/mqlens/mqlens-mongodb/issues/91) | Data generation (Faker) |
| [#188](https://github.com/mqlens/mqlens-mongodb/issues/188) | Read-only / production-safeguard connection mode |

## Shipped — v0.12.0 (Jul 16, 2026)

DBA & operations: [release notes](https://github.com/mqlens/mqlens-mongodb/releases/tag/mqlens-v0.12.0)

| Issue | Title |
|-------|-------|
| [#90](https://github.com/mqlens/mqlens-mongodb/issues/90) | Index usage stats + ESR suggestions |
| [#93](https://github.com/mqlens/mqlens-mongodb/issues/93) | Validation rules editor ($jsonSchema) |
| [#114](https://github.com/mqlens/mqlens-mongodb/issues/114) | Cluster health monitor (replica set) |
| [#92](https://github.com/mqlens/mqlens-mongodb/issues/92) | Document diff |

## Shipped — v0.11.0 (Jul 13, 2026)

Shell & connections: mongosh auto-detect + guided install (#124), optional bundled binary (#125), SSH agent / certificate auth (#130).

## Shipped — v0.10.0 (Jun 26, 2026)

Import, export & migration: GridFS upload/delete (#126), BSON + NDJSON import/export (#127), streaming background import (#128), filtered export (#129), cross-cluster copy (#122), URI import/export + redaction (#115).

## Shipped — v0.9.0 (Jun 16, 2026)

Stability & polish: per-tab query editor state (#120), sidebar search shortcut (#131), UI zoom (#119), connection color tags (#34), offline-graceful updater (#133), shortcuts reference (#132), ExportView + TaskManager tests (#134).

## Shipped earlier

- Command palette (#94)
- Sidebar folders, pins, favorites (#95)
- Curated theme system (#96)
- Font size setting (#113)
- MongoDB user management UI (#108)
- Cluster monitoring tab (#50)

## Suggest something new

Open a [feature request](https://github.com/mqlens/mqlens-mongodb/issues/new?template=feature_request.yml) or comment on [#28](https://github.com/mqlens/mqlens-mongodb/issues/28).
