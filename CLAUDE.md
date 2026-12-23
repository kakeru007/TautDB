# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

TautDB: a cross-platform desktop app (macOS universal for Apple Silicon & Intel, Windows x64, Rust + Tauri 2) for MariaDB, MySQL, PostgreSQL, and SQLite work — DB Designer (tables/columns/indexes/FKs/views/routines & Navicat-style editable Data tab), SQL query editor with formatter & inline grid editing, version-upgrade audit, database clone, LTS target provisioner, and cross-engine column-mapped data transfer with CRC32 checksum verification. Typical use: upgrading MariaDB/MySQL LTS versions or migrating cleanly across engines. Bilingual UI (ID | EN), code comments and Indonesian/English docs.

**The git repo contains only `tautdb/` plus GitHub workflow files.** `.gitignore` is a whitelist (`/*` then `!/tautdb/`, `!/.github/`, …). The working directory may also hold local, untracked files (scripts, backups, `.env`); they are intentionally outside git and the app does not depend on them — don't add them to git or reference them from tracked files.

## Commands

```bash
cd tautdb/src-tauri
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

Frontend is plain HTML/CSS/JS in `tautdb/ui/` (no build step). Every backend call goes through one Tauri command `call` → `lib.rs::dispatch(cmd, args)` (args camelCase as sent by `invoke`); add new commands there. `cancel_job`/`query_cancel` are separate commands so they don't queue behind work. `theme.js` applies the saved theme before first paint (CSP forbids inline scripts).

Backend modules in `src-tauri/src/`:

- `store.rs`: connection profiles in `~/Library/Application Support/TautDB/` (macOS) / `%APPDATA%\TautDB\` (Windows) with `0700`/`0600` permissions, passwords/secrets in macOS Keychain / Windows Credential Manager (`keyring`) with an in-memory cache, reports, `new_id()`.
- `db.rs`: connections (session init: utf8mb4, `time_zone='+00:00'`, strips `NO_BACKSLASH_ESCAPES`), per-profile pool, TLS modes, metadata, `enforce_strict`, KILL QUERY registry.
- `designer.rs`: load table → diff → CREATE/ALTER; apply recomputes the plan and refuses if it differs from the previewed SQL.
- `query.rs`: SQL splitter (DELIMITER aware), risk classifier, per-editor sessions. Read mode = statement whitelist + `READ ONLY` tx. Tx mode holds changes until `query_finish`. Risky or non-InnoDB writes need `confirmed`.
- `grid.rs`: inline result editing. Editability comes from server column metadata (org table + alias, key present, base table). Changes are applied in one tx with key + old-value WHERE and CLIENT_FOUND_ROWS.
- `objects.rs`: views/routines via CREATE OR REPLACE.
- `i18n.rs`: `tr!(id, en, args…)` picks the backend message language; the UI calls `set_lang` on load and on language change (default `id`). New user-facing backend messages use `tr!`; UI code must not match on message wording.
- `lock.rs`: while locked, `dispatch` rejects everything except `lock_status`/`unlock`/`set_lang`. Touch ID uses objc2-local-authentication; the optional app password is PBKDF2 in the Keychain.
- `audit.rs`, `transfer.rs`, `clone.rs`: the upgrade and migration workflows. PostgreSQL has its own halves: `clone_pg.rs` + `clone_pg_objs.rs` (enum/domain types, functions/procedures, triggers) (schema clone: designer CREATE → CRC32-verified transfer → exact server index/constraint definitions → FKs after data → views; copies sequence options/position), `audit_pg.rs` (upgrade audit), `dump_pg.rs` (schema-agnostic `.sql` export/import: atomic import, checksum manifest, pg_dump files incl. COPY), `diff_pg.rs` (schema diff/sync in one transaction; shared core `diff::diff_designs`), `designer_pg.rs`. `clone`/`audit`/`diff` dispatch on engine; mixed-engine clone is rejected. PG integration tests are `it_pg*` (need `ADS_PG`, optional `ADS_PG_TGT`, `ADS_PW`; CI job `test-postgres` on PG 13/17).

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

**Rule for every fix or new feature (Claude must follow this, in order):**

1. **Branch first, never on `main`.** `git switch main && git pull`, then `git switch -c <prefix>/<topic>` with `feat/` (feature), `fix/` (bug), `refactor/`/`chore/` (cleanup, CI, deps), `docs/`. One topic per branch. If the change depends on an unmerged branch, branch from that branch instead and target the PR at it (stacked PR); say so to the user.
2. **Don't mix topics.** If the working tree has unrelated changes or the current branch is for another topic, stop and ask before continuing.
3. **Implement + test.** Behavior changes get new/updated tests (unit, integration, or `tests/ui.test.js`). Write paths must keep the data-safety invariants below.
4. **Update docs in the same branch** when behavior changes: in-app Panduan (`ui/index.html`), README, and an entry under `## [Belum dirilis]` in `CHANGELOG.md` (Ditambahkan / Diubah / Diperbaiki).
5. **Local checks before commit:** `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test --lib`, `node --check ui/*.js` (UI changes). Run integration/E2E when the touched area is covered by them and the containers are available; otherwise say they were not run.
6. **Commit** small, imperative, ≤ 72-char first line, Indonesian (e.g. `Perbaiki …`, `Tambah …`).
7. **Push and open a PR** with `gh pr create` filled from `.github/PULL_REQUEST_TEMPLATE.md` (Ringkasan, Jenis perubahan, Cara menguji, checklist, Keamanan data). Use `--draft` if not ready.
8. **Never merge or push to `main` yourself.** The user squash-merges after CI is green and review; report the PR link and CI status.

- Work on `feat/…`, `fix/…`, `chore/…` branches and open a PR using the template; squash-merge after CI is green (CONTRIBUTING.md). `.github/rulesets/main.json` holds the main-branch protection, to be applied once the plan allows rulesets on private repos.
- CI (`.github/workflows/ci.yml`, ubuntu): fmt, clippy `-D warnings`, `node --check`, then unit + integration tests against MariaDB 10.1.38/11.4 service containers, TLS servers generated in-job, and the Playwright E2E.
- Release (`.github/workflows/release.yml`, macOS): push tag `vX.Y.Z` matching `version` in both `Cargo.toml` and `tauri.conf.json` → draft GitHub Release with an ad-hoc-signed universal macOS `.dmg` (Apple Silicon + Intel). Before publishing, the maintainer runs `tautdb/scripts/build-signed.sh --upload vX.Y.Z` on their Mac to replace the assets with a universal build signed by the local self-signed certificate (stable Keychain ACL across versions). The private key never goes to CI. Update CHANGELOG.md in the release PR.
