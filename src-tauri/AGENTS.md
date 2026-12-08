# src-tauri

## OVERVIEW
Rust backend (Tauri 2, `etcd-client` 0.18 with TLS). Owns every etcd call and config persistence. Earned its own file: separate language and toolchain, 4.4k LOC in 7 files.

## WHERE TO LOOK
| Task | Location | Notes |
|------|----------|-------|
| Add/change a Tauri command | `src/main.rs` | all 39 `#[tauri::command]` fns + `generate_handler![]` list |
| Shared state | `src/main.rs` `AppState` | `connections`, `connection_configs`, `active_watches`, each a Tokio `Mutex<HashMap<..>>` keyed by connection id |
| etcd operations, TLS, pagination, watches | `src/etcd.rs` | 1.7k lines; error classification + reconnect on transient errors |
| Auth error types | `src/auth_error.rs` | pulled into `etcd.rs` via `#[path]`, not a `mod` in main |
| Saved connections / history | `src/config.rs` | JSON under `dirs` config dir; passwords `skip_serializing` |
| Docker-backed tests | `src/integration_tests.rs`, `src/stress_tests.rs`, `src/test_helpers.rs` | testcontainers; `#[cfg(test)]` modules |
| Window/plugin permissions | `capabilities/default.json` | fs scoped to `$APPCONFIG/**`, `$APPDATA/**`; shell-open HTTP(S) only |
| Ignored RustSec advisories | `.cargo/audit.toml` | each ignore has a reason; keep it that way |
| CI test output | `.config/nextest.toml` | `ci` profile writes JUnit |

## CONVENTIONS
- Commands return `Result<T, String>`; internal code uses `anyhow`/`thiserror`, mapped to strings at the command boundary. The frontend pattern-matches those strings (`formatError` in `src/features/keys/keys-store.ts`), so changing error text can break UI messages.
- Command params are snake_case in Rust; the frontend passes camelCase (`connectionId`), Tauri converts.
- Adding a command = fn in `main.rs` + entry in `generate_handler![]` + wrapper in `src/commands/<domain>.ts` + DTO in `src/commands/types.ts`.
- New filesystem/plugin access needs a matching permission in `capabilities/default.json`.

## ANTI-PATTERNS
- No `unwrap()`/`expect()` in command paths; they only appear in tests and the final `.run(...)`.
- Never serialize passwords into config JSON.
- Do not hold a `connections` lock across unrelated awaits; every command contends on the same mutex.

## COMMANDS
```bash
task clippy                 # cargo clippy -- -D warnings (creates ../dist stub first)
task test:be                # unit tests, skips integration_tests + stress_tests
cargo test                  # full suite, needs Docker (testcontainers)
task fmt / task fmt:fix
```

## NOTES
- `cargo build`/`clippy` fail without `../dist`; `task ensure-dist` (dependency of clippy/test:be) creates it.
- MSRV 1.77.2 (`Cargo.toml`); CI uses `cargo llvm-cov nextest --profile ci`.
