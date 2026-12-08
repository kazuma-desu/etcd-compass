# src/features

## OVERVIEW
One folder per etcd domain (keys, auth, cluster, connections, leases, watch): UI + Zustand store + colocated tests. Earned its own file: 51 files, 6 subdomains, holds most frontend logic.

## WHERE TO LOOK
| Task | Location | Notes |
|------|----------|-------|
| Key list/tree, CRUD, import/export | `keys/keys-store.ts` | 958 lines; central store, imported by most key components via `./keys-store` |
| Key value rendering | `keys/ValueViewer.tsx`, `keys/JsonViewer.tsx` | JsonViewer is 645 lines |
| Bookmarks | `keys/bookmarks-store.ts` | separate store, not part of keys-store |
| Connection form + validation | `connections/ConnectionForm.tsx`, `connection-schema.ts` | react-hook-form + zod |
| Active connection id | `connections/connection-store.ts` | other stores read `connectionId` from here |
| Users/roles/auth enable | `auth/` | only feature with a barrel `index.ts` (5 exports) |
| Cluster status, metrics charts | `cluster/cluster-store.ts`, `MetricsDashboard.tsx` | recharts |
| Leases | `leases/lease-store.ts` | |
| Watches | `watch/WatchPanel.tsx` | no store; uses `@/commands/watch` (`invoke` + `listen`) |

## CONVENTIONS
- Store file naming: `<domain>-store.ts`, created with `zustand` `create`; components are PascalCase `.tsx`.
- Stores call `@/commands/*` wrappers, never `invoke` directly.
- Errors: stores catch, map Rust error strings to user text (e.g. `formatError` in `keys-store.ts`), and surface via `sonner` `toast`.
- etcd-operation commands take `connectionId` first (from `connection-store`); config/history commands key on `endpoint` instead.
- Tests sit beside the source: `*.test.ts(x)`; bug-fix tests use `*.regression.test.ts(x)`.
- Tests rely on global mocks in `src/test/setup.ts` (`invoke`, dialog/fs plugins, `sonner`, `matchMedia`); most store tests additionally `vi.mock` the `@/commands/<domain>` wrappers and set `mockResolvedValue` per case.
- Import across features with `@/features/<domain>/...`; within a feature use `./`.

## ANTI-PATTERNS
- Do not add a new barrel file per feature; only `auth/` has one, everything else is imported by path.
- Do not add a router; `src/app/AppShell.tsx` switches feature views directly.
- Do not put shared UI here; cross-feature components go in `src/shared/components/`, primitives in `src/components/ui/`.
- New Rust-backed behavior needs a wrapper in `src/commands/` and a DTO in `src/commands/types.ts` first.
