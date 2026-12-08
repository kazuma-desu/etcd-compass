# PROJECT KNOWLEDGE BASE

**Generated:** 2026-12-08
**Commit:** 322ef4d
**Branch:** main

## OVERVIEW
ETCD Compass: desktop etcd client. Tauri 2 shell, Rust backend (`etcd-client`) in `src-tauri/`, React 19 + TypeScript + Vite frontend in `src/` with Zustand, Tailwind 3, shadcn/Radix.

## STRUCTURE
```
etcd-compass/
├── src/
│   ├── app/            # App.tsx root, AppShell.tsx = view switching (no router)
│   ├── commands/       # typed invoke() wrappers, one file per domain; types.ts = DTOs
│   ├── features/       # domain UI + stores (see src/features/AGENTS.md)
│   ├── components/ui/  # shadcn primitives, imported one file at a time
│   ├── shared/         # cross-feature components + hooks
│   ├── lib/utils.ts    # cn() - most-imported module (42 imports)
│   ├── scripts/        # test for scripts/convert-junit-to-sonar.cjs
│   └── test/setup.ts   # global vitest mocks
├── src-tauri/          # Rust backend (see src-tauri/AGENTS.md)
├── e2e/                # Playwright specs + testcontainers etcd setup
├── scripts/            # CI JUnit -> Sonar converter
└── Taskfile.yml        # canonical local check/lint/test entry
```

## WHERE TO LOOK
| Task | Location | Notes |
|------|----------|-------|
| New etcd capability end to end | `src-tauri/src/main.rs` -> `src/commands/<domain>.ts` -> `src/features/<domain>/*-store.ts` | all three layers, plus DTO in `src/commands/types.ts` |
| Top-level layout, tabs, shortcuts | `src/app/AppShell.tsx` | 513 lines |
| Keyboard shortcuts | `src/shared/hooks/use-keyboard-shortcuts` | |
| Command palette, error boundaries, tab bar | `src/shared/components/` | |
| UI primitive | `src/components/ui/<name>.tsx` | `button` imported 30x; no barrel |
| Global test mocks | `src/test/setup.ts` | mocks `invoke`, dialog/fs plugins, `sonner`, `matchMedia` |
| E2E fixtures/etcd container | `e2e/fixtures.ts`, `e2e/global-setup.ts` | |
| CI pipeline | `.github/workflows/ci.yml` | only workflow; builds artifacts, no release publishing |

## CODE MAP
| Symbol | Type | Location | Refs | Role |
|--------|------|----------|------|------|
| `cn` | fn | `src/lib/utils.ts` | 42 | Tailwind class merge |
| `Button` | component | `src/components/ui/button.tsx` | 30 | base primitive |
| `useKeysStore` | store | `src/features/keys/keys-store.ts` | 20 | key browser state + CRUD |
| `@/commands/types` | module | `src/commands/types.ts` | 11 | DTOs mirroring Rust structs |
| `useConnectionStore` | store | `src/features/connections/connection-store.ts` | 7 | active connection id |
| `AppState` | struct | `src-tauri/src/main.rs` | - | per-connection clients, configs, watches |
| `EtcdClient` | struct | `src-tauri/src/etcd.rs` | - | wraps `etcd-client`, error classes, reconnect |

## CONVENTIONS
- Biome, not ESLint/Prettier: tabs, double quotes, organized imports. `noExplicitAny` and `noNonNullAssertion` are warnings, keep them at zero.
- Import from `src/` via `@/`; relative `./` only inside a folder. No deep `../../`.
- TS strict with `noUnusedLocals`/`noUnusedParameters`; typecheck uses `tsconfig.app.json`.
- Vitest tests colocated as `*.test.ts(x)` under `src/` only; `e2e/` is Playwright and excluded from vitest.
- Coverage thresholds enforced (lines 54, functions 49, branches 46, statements 53); new code must not drop them.
- Vite dev server is pinned to port 1420 (`strictPort`); Tauri `devUrl` depends on it.

## ANTI-PATTERNS (THIS PROJECT)
- Never call `invoke` from components or stores; go through `src/commands/*`.
- No `@ts-ignore` (forbidden in PR checklist); `eslint-disable no-console` exists only in `e2e/fixtures.ts` and `FeatureErrorBoundary.tsx`.
- Never commit secrets: lefthook runs trufflehog on pre-commit and pre-push.
- Do not hand-edit `test-results/` or `coverage/`; reporters regenerate them.

## COMMANDS
```bash
pnpm install --frozen-lockfile  # what CI/Taskfile run (pnpm 12, see packageManager)
task dev                   # tauri dev (vite on :1420)
task check                 # full local CI: biome, typecheck, clippy, fmt, vitest, cargo unit tests
pnpm test                  # vitest run
pnpm test:coverage
pnpm typecheck
pnpm exec biome check .    # what CI and pre-push run (pnpm lint is lint-only)
pnpm test:e2e              # Playwright, needs Docker
task build                 # tauri build
```

## NOTES
- Hooks: lefthook pre-push runs coverage, clippy and full `cargo test` (Docker needed); skip only for merges/rebases as configured.
- README says "etcd3-rs"; the real crate is `etcd-client` 0.18. Docs say Node 18+; CI uses Node 24.
- `src/commands/config.ts` wraps `update_connection_favorite`, `duplicate_connection`, `import_connections`, which have no Rust handler and no callers; calling them fails at runtime.
- Linux builds need webkit2gtk-4.1, libappindicator3, protobuf-compiler (see CONTRIBUTING.md).
