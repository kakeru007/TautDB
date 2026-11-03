# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

Tooling to migrate a MariaDB 10.1.38 server (a 6.88 GB `mysqldump --all-databases`, `all_databases_2026-10-27.sql`, or a live source) to MariaDB 10.11/11.4 LTS for a Laravel 13 app. The 23 source databases (`iac`, `iac_acc`, `iac_hrd`, ...) are **consolidated into a single database `iac`**, with sub-database objects renamed using a module prefix (`iac_acc.foo` -> `iac.acc_foo`). README.md (Indonesian) has the full prefix table and rationale. Code comments and log output are also in Indonesian.

There is no build system, test suite or linter for the PHP/Bash parts. Docs/comments mention both "10.11" and "11.4"; the compose file actually runs `mariadb:11.4`.

## Commands

All entry points go through `migrate_mariadb.sh` (reads `.env.migration`; copied from `.env.migration.example` if missing):

```bash
./migrate_mariadb.sh reset-container        # wipe container + volume
./migrate_mariadb.sh prepare-dump [FILE]    # run process_dump.php -> backups/prepared_dump/
./migrate_mariadb.sh restore-dump [FILE]    # staged restore into target
./migrate_mariadb.sh verify-dump            # check target against manifest.json
./migrate_mariadb.sh migrate-dump [FILE]    # prepare + restore + verify
./migrate_mariadb.sh migrate-from-source    # live pull from SRC_HOST:SRC_PORT
./migrate_mariadb.sh audit|dump|restore|verify|full   # live server-to-server mode

docker compose -f docker-compose.mariadb1011.yml up -d   # target DB (:3311)
php process_dump.php --action=prepare --dump=FILE.sql[.gz] --out-dir=... --target-db=iac
php verify_migration.php --mode=audit|verify --env=.env.migration
```

The dump file is looked up next to the script (`.sql.gz` preferred over `.sql`); `.env.migration` and `backups/` are gitignored.

## Architecture

**Dump pipeline (`process_dump.php` + `migrate_mariadb.sh`)** — the core of the repo. `process_dump.php` streams the huge dump (never loads it whole) and writes small schema artifacts to `backups/prepared_dump/` (`01_databases.sql` ... `06_users_grants.sql`, `manifest.json`, `audit_dump_report.txt`). It rewrites table/FK/view/trigger/routine references to the consolidated `iac` names, converts MyISAM -> InnoDB (`ROW_FORMAT=DYNAMIC`, adds `KEY idx_auto_<col>` for composite AUTO_INCREMENT), makes date columns `NULL DEFAULT NULL`, and types 13 known JSON columns as native `JSON`. `restore-dump` then applies stages in an order that matters:
1. schema, 2. **stream the data directly from the original dump** (rewriting `0000-00-00` -> `NULL` on the fly; no duplicate 7 GB file), 3. routines (before views, because views call cross-DB functions), 4. views, 5. triggers **last** (so they don't fire during data load).
The raw dump must not be imported directly: it contains `mysql.user`/`mysql.proc` table definitions that break 10.4+, so the `mysql` system block is isolated and routines are re-extracted from `mysql.proc` as `CREATE PROCEDURE/FUNCTION`.

**Verification (`verify_migration.php`)** — `--mode=audit` checks source compatibility (new reserved words, engines, orphaned DEFINERs, zero-dates); `--mode=verify` compares row counts, columns/indexes, `CHECKSUM TABLE`, and trigger/routine counts. `verify-dump` checks the target against `manifest.json` instead of a live source.

**`acidatama-db-studio/`** — standalone macOS desktop app (Rust + Tauri 2, `mysql` crate), independent of the PHP tooling. Frontend is plain HTML/CSS/JS in `acidatama-db-studio/ui/` (no build step, uses `window.__TAURI__.core.invoke`); (the former PHP web Studio and repo-root `ui/` were removed; the desktop app replaces them). Backend modules in `src-tauri/src/`: `lib.rs` (single Tauri command `call` → `dispatch(cmd, args)`; add new commands there), `designer.rs` (DB Designer: load → diff → CREATE/ALTER with expected-SQL check), `query.rs` (SQL editor sessions: read mode = whitelist + READ ONLY tx; tx mode holds changes until `query_finish`; risky/non-InnoDB writes need `confirmed`), `objects.rs` (views/routines saved via CREATE OR REPLACE), `grid.rs` (inline result editing; editability decided from server column metadata incl. alias, applied in one tx with key + old-value WHERE and CLIENT_FOUND_ROWS), `lock.rs` (app lock: `dispatch` rejects every command except `lock_status`/`unlock` while locked; Touch ID via objc2-local-authentication, PBKDF2 app password in Keychain; bridge sets `ADS_NO_SYSTEM_AUTH=1`), `store.rs` (connection profiles in `~/Library/Application Support/AcidatamaDBStudio/`, passwords in macOS Keychain, JSON reports), `db.rs`, `audit.rs`, `transfer.rs`, `clone.rs`. See `acidatama-db-studio/README.md`.
Data-safety invariants to preserve when editing `transfer.rs` / `clone.rs`:

- Source reads run in `START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY`.
- Target sessions run in `STRICT_ALL_TABLES` with `foreign_key_checks=1`, and both sides use `time_zone='+00:00'`.
- Atomic mode wraps the whole write in one transaction, using `DELETE` instead of `TRUNCATE` so the delete can be rolled back.
- Any `error`-level issue from `prepare`/`analyze` blocks execution.
- Verification compares per-column and per-row CRC32 sums computed by the same `cs_expr` on both sides.
- In clone, FKs are stripped from the DDL and re-added after the data loads.
- Destructive options require a `confirm_*` flag that the backend checks.

```bash
cd acidatama-db-studio/src-tauri
cargo test                                   # unit tests
cargo tauri dev | cargo tauri build          # needs: cargo install tauri-cli --version "^2" --locked
# integration tests (skipped unless ADS_IT=1); containers on 3391 (mariadb:10.1.38) / 3392 (mariadb:11.4):
ADS_IT=1 ADS_SRC=127.0.0.1:3391 ADS_TGT=127.0.0.1:3392 ADS_PW=testpw cargo test -- --test-threads=1 --nocapture
```

UI e2e: `cargo run --example ui_bridge -- 1430` serves `ui/` over HTTP with a `__TAURI__` shim backed by `dispatch()` (memory-only secrets, temp data dir via `ADS_MEMORY_SECRETS`/`ADS_DATA_DIR`), driven by `tests/ui.test.js` (Playwright). TLS: `ConnConfig.tls_mode` is `off|verify|verify_ca|insecure` (+ optional `tls_ca` PEM/DER); legacy `tls: true` maps to `insecure` via `tls_effective()`. Native-tls uses the macOS trust store. Under `cfg(test)`, `store::get` resolves connections from the in-memory `TEST_CONNS` and reports go to a temp dir, so tests never touch the Keychain.

## Notes

- `.env.migration.example` has a stale comment pointing to `deploy/migration/`; the files live at the repo root.
- README refers to the repo as `/Volumes/Project/mariadb-migration-tool`; the actual path is `/Volumes/Project/database-migration-tool`.
- Config (`SRC_*`, `TGT_*`, `MIGRATE_DBS`, `PARALLEL_JOBS`, `CONVERT_MYISAM_TO_INNODB`, `STRIP_DEFINER`, `MIGRATE_ROUTINES/VIEWS/TRIGGERS/GRANTS`) is shared by the Bash, PHP and Docker pieces through `.env.migration` / environment variables.
- Default target credentials in the examples are `root`/`toor` on port 3311.

## Workflow (GitHub)

- `main` is protected by convention (and by `.github/rulesets/main.json` once the plan allows rulesets): work on `feat/…`, `fix/…`, `chore/…` branches and open a PR using the template; squash-merge after CI is green. See CONTRIBUTING.md.
- CI (`.github/workflows/ci.yml`, ubuntu): `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `node --check`, then unit + integration tests against MariaDB 10.1.38/11.4 service containers, TLS servers on 3393/3394 generated in-job, and the Playwright E2E (`acidatama-db-studio/tests`, `npm ci`). Keep code rustfmt-clean (`rustfmt.toml`: max_width 140) and clippy-clean.
- Release (`.github/workflows/release.yml`, macOS): push tag `vX.Y.Z` matching `version` in both `Cargo.toml` and `tauri.conf.json` → draft GitHub Release with the .dmg. Update CHANGELOG.md in the release PR.
