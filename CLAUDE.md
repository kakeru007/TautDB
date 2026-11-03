# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

ACIDATAMA DB STUDIO: a macOS desktop app (Rust + Tauri 2, `mysql` crate) for MariaDB work — DB Designer (tables/columns/indexes/FKs/views/routines), SQL query editor with inline grid editing, version-upgrade audit, database clone, and custom column-mapped data transfer with checksum verification. Built for migrating a MariaDB 10.1.38 server to 11.4 LTS. UI text, code comments, and docs are in Indonesian.

**The git repo contains only `acidatama-db-studio/` plus GitHub workflow files.** `.gitignore` is a whitelist (`/*` then `!/acidatama-db-studio/`, `!/.github/`, …). The working directory also holds the user's legacy dump-migration tooling (`migrate_mariadb.sh`, `process_dump.php`, `verify_migration.php`, `.env.migration`, `backups/`, root `README.md`); it is local-only, intentionally untracked, and the app does not depend on it — don't re-add it to git or reference it from tracked files.

## Commands

```bash
cd acidatama-db-studio/src-tauri
cargo tauri dev | cargo tauri build          # needs: cargo install tauri-cli --version "^2" --locked
cargo fmt && cargo clippy --all-targets -- -D warnings   # CI enforces both (rustfmt.toml: max_width 140)
cargo test --lib                             # unit tests
cargo test --lib designer::tests::create_table_sql      # single test
# integration tests (skipped unless ADS_IT=1); containers on 3391 (mariadb:10.1.38) / 3392 (mariadb:11.4):
ADS_IT=1 ADS_SRC=127.0.0.1:3391 ADS_TGT=127.0.0.1:3392 ADS_PW=testpw cargo test --lib -- --test-threads=1 --nocapture
# TLS test needs ADS_TLS_DIR with ca.pem/other-ca.pem and TLS servers on 3393 (cert for 127.0.0.1) / 3394 (cert for another host)
# UI e2e (after the integration tests, which leave the expected `legacy`/`app` databases):
cargo run --example ui_bridge -- 1430 &
cd ../tests && npm ci && npm test
```

## Architecture

Frontend is plain HTML/CSS/JS in `acidatama-db-studio/ui/` (no build step). Every backend call goes through one Tauri command `call` → `lib.rs::dispatch(cmd, args)` (args camelCase as sent by `invoke`); add new commands there. `cancel_job`/`query_cancel` are separate commands so they don't queue behind work. `theme.js` applies the saved theme before first paint (CSP forbids inline scripts).

Backend modules in `src-tauri/src/`:

- `store.rs`: connection profiles in `~/Library/Application Support/AcidatamaDBStudio/` (0600), passwords/secrets in macOS Keychain with an in-memory cache, reports, `new_id()`.
- `db.rs`: connections (session init: utf8mb4, `time_zone='+00:00'`, strips `NO_BACKSLASH_ESCAPES`), per-profile pool, TLS modes, metadata, `enforce_strict`, KILL QUERY registry.
- `designer.rs`: load table → diff → CREATE/ALTER; apply recomputes the plan and refuses if it differs from the previewed SQL.
- `query.rs`: SQL splitter (DELIMITER aware), risk classifier, per-editor sessions. Read mode = statement whitelist + `READ ONLY` tx. Tx mode holds changes until `query_finish`. Risky or non-InnoDB writes need `confirmed`.
- `grid.rs`: inline result editing. Editability comes from server column metadata (org table + alias, key present, base table). Changes are applied in one tx with key + old-value WHERE and CLIENT_FOUND_ROWS.
- `objects.rs`: views/routines via CREATE OR REPLACE.
- `lock.rs`: while locked, `dispatch` rejects everything except `lock_status`/`unlock`. Touch ID uses objc2-local-authentication; the optional app password is PBKDF2 in the Keychain.
- `audit.rs`, `transfer.rs`, `clone.rs`: the upgrade and migration workflows.

Data-safety invariants (also in CONTRIBUTING.md; keep them when editing write paths):

- Source reads run in `START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY`.
- Target sessions run `STRICT_ALL_TABLES` with `foreign_key_checks=1`.
- Atomic transfer uses one transaction, with `DELETE` rather than `TRUNCATE` so the delete can be rolled back.
- `error`-level preflight issues block execution.
- Verification compares per-column and per-row CRC32 sums from the same `cs_expr` on both sides.
- Clone strips FKs from the DDL and re-adds them after the data loads.
- Destructive actions require `confirm*` flags that the backend checks.

Testing hooks:

- `cfg(test)`: `store::get` reads the in-memory `TEST_CONNS`, so tests never touch the Keychain.
- `examples/ui_bridge.rs` serves `ui/` with a `__TAURI__` shim backed by `dispatch()`. It sets `ADS_MEMORY_SECRETS`, `ADS_DATA_DIR`, and `ADS_NO_SYSTEM_AUTH`.

TLS: `ConnConfig.tls_mode` is `off|verify|verify_ca|insecure` (+ optional `tls_ca`). Legacy `tls: true` maps to `insecure`.

## Workflow (GitHub)

- Work on `feat/…`, `fix/…`, `chore/…` branches and open a PR using the template; squash-merge after CI is green (CONTRIBUTING.md). `.github/rulesets/main.json` holds the main-branch protection, to be applied once the plan allows rulesets on private repos.
- CI (`.github/workflows/ci.yml`, ubuntu): fmt, clippy `-D warnings`, `node --check`, then unit + integration tests against MariaDB 10.1.38/11.4 service containers, TLS servers generated in-job, and the Playwright E2E.
- Release (`.github/workflows/release.yml`, macOS): push tag `vX.Y.Z` matching `version` in both `Cargo.toml` and `tauri.conf.json` → draft GitHub Release with the .dmg. Update CHANGELOG.md in the release PR.
