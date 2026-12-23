<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../.github/tautdb-logo-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../.github/tautdb-logo.svg">
  <img src="../.github/tautdb-logo.svg" width="220" alt="TautDB — Open Source">
</picture>

![CI](https://github.com/kakeru007/TautDB/actions/workflows/ci.yml/badge.svg)
![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-2E9E48.svg)
![Built with: Rust & Tauri 2](https://img.shields.io/badge/Built%20with-Rust%20%26%20Tauri%202-EE7D1F.svg)
![Platform: macOS Universal & Windows](https://img.shields.io/badge/Platform-macOS%20Universal%20%C2%B7%20Windows%20x64-111111.svg)
![Engines: MariaDB | MySQL | PostgreSQL | SQLite](https://img.shields.io/badge/Engines-MariaDB%20%C2%B7%20MySQL%20%C2%B7%20PostgreSQL%20%C2%B7%20SQLite-0a66d8.svg)

</div>

**TautDB** is an open-source **macOS & Windows** desktop database studio and **lossless migration toolkit** built with **Rust + Tauri 2** for **MariaDB**, **MySQL**, **PostgreSQL**, and **SQLite**.

It combines everyday GUI administration (multi-tab SQL editor, autocomplete, SQL formatter, inline grid editing in both SQL Query and DB Designer Data tab, Value/JSON Inspector, OpenSSH tunnel, Keychain/Credential Manager + Touch ID lock, signed in-app Auto-Updater) with a strict, transaction-safe migration engine that verifies every transferred column and row using **CRC32 checksums**.

---

## Why TautDB?

Most lightweight GUIs stop at ad-hoc queries, while bulk migration tools silently truncate strings, shift `TIMESTAMP` timezones, break `IDENTITY`/`AUTO_INCREMENT` sequences, or leave partial rows behind on error. TautDB is built around **strict verification + zero silent data loss**:

- **Lossless Migration Engine**: Reads sources inside a consistent `READ ONLY` snapshot, runs full preflight content validation (`NULL` into `NOT NULL`, length overflow, invalid `0000-00-00` dates, non-numeric text into numeric columns), writes with `STRICT_ALL_TABLES` + `time_zone='+00:00'` inside an atomic transaction (automatic `ROLLBACK` on any failure), and verifies every column and row via canonical **CRC32 checksums** (`TERVERIFIKASI`).
- **Fast & Resilient Half-Duplex Streaming**: Uses O(N) keyset chunked reads (`chunk_size_for_col_kinds`) and capped batch packets (`≤ 2,000` parameters / `≤ 2 MB`) with `TCP keepalive` and automatic session reconnection — avoiding virtual-socket/VM backpressure stalls (verified on Kiri `v0.3.0`) while reaching up to **116,803 rows/s** *with full atomic transactions and CRC32 checksum verification enabled*.
- **Native Desktop Footprint (`macOS` & `Windows x64`)**: Pure Rust backend + zero-bundler HTML/CSS/JS frontend (`Tauri 2`), no Electron runtime overhead, OS-adaptive shortcut labels (`⌘` on macOS, `Ctrl`/`Alt`/`Shift` on Windows), and platform-native app icons (`icon.icns` + transparent `icon.ico`).
- **Signed In-App Auto-Updater**: Checks GitHub Releases (or a configurable update feed), verifies **Minisign** signatures before installation, and blocks restart while any SQL transaction or transfer/clone/dump job is active.
- **Security First**:
  - Database passwords & SSH passphrases stored in **macOS Keychain** or **Windows Credential Manager** (never plaintext JSON; private files created atomically with `0600` permissions in `0700` directories).
  - App lock via **macOS Touch ID / LocalAuthentication** and PBKDF2-HMAC-SHA256 fallback password (210,000 iterations with tiered lockout), enforced at the backend `dispatch()` gate.
  - Built-in **OpenSSH Tunnel** (`Private Key`, `Password via SSH_ASKPASS`, or `ssh-agent` / `~/.ssh/config`) using injection-safe PowerShell askpass on Windows and `/bin/sh` on Unix.
  - **Backend-enforced Read-Only mode** (`store::require_writable` + DB `READ ONLY` enforcement even for `WITH … DELETE` or `EXPLAIN ANALYZE DELETE` queries).
  - Explicit confirmation gates enforced on the backend for destructive actions (`DROP`, `TRUNCATE`, overwrite, risky SQL imports).
- **Thoughtful Daily UX**:
  - Navicat-style **Connection Groups**, marker colors, tags, and pointer drag-and-drop.
  - Side-by-side **LTS Target Provisioner** supporting **Docker** (auto-detecting **Kiri**, OrbStack, Rancher Desktop, and Docker Desktop), **Podman**, and **Native OS** (`apt` / `dnf` / Homebrew), with selectable **Named Volume**, **Bind Mount (Host Folder)** via native folder picker, or **Ephemeral** storage — plus **1-click upgrade workflow shortcuts** across Provision → Audit → Clone → Schema Diff.
  - Multi-tab **SQL Editor** with schema autocomplete (`⌃Space` / `Ctrl+Space`), **SQL Formatter** (`⇧⌘F` / `Ctrl+Shift+F`), multi-statement & `DELIMITER` / `$$` dollar-quote support.
  - Inline **Data Grid Editor** with old-value optimistic concurrency checks + **Value / JSON Inspector** drawer — in SQL Query results and in the DB Designer **Data tab**, with optional manual transactions (**Start Transaction → Commit / Rollback**).
  - **ERD Diagram preview** for all 4 engines: auto-layout by FK dependency, crow's foot notation (dashed = nullable FK), click-to-highlight relations, drag & saved positions, keys-only view, and **SVG export**.
  - Instant **Bilingual UI (`EN | ID`)** and **2-bar progress overlay** (overall + per-table progress, step pills, live stopwatch, and server heartbeat).

---

## Engine Feature Matrix

TautDB supports 4 engines natively and exposes exact engine capabilities via `Engine::capabilities()`:

| Feature | MariaDB | MySQL | PostgreSQL | SQLite | Notes |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **Connections, Groups, Colors, Tags & Read-Only Lock** | ✅ | ✅ | ✅ | ✅ (local) | Keychain / Credential Manager secret storage & backend `READ ONLY` guardrails. |
| **TLS Modes & Native OpenSSH Tunnel** | ✅ | ✅ | ✅ | — | Full verify (`CA + host`), CA-only, insecure warning, or off. |
| **Explorer, Table Data Browser & Inline Grid Edit** | ✅ | ✅ | ✅ | ✅ | PK-checked updates, `+ Row`, `Delete`, manual Tx (`Commit`/`Rollback`), and **Value/JSON Inspector**. |
| **Multi-Tab SQL Query, Autocomplete & Formatter** | ✅ | ✅ | ✅ | ✅ | Safe **Read-Only**, manual **Transaction**, or **Auto-Commit** modes. |
| **Custom Transfer & Batch Pipelines (6-Way Cross-Engine)** | ✅ | ✅ | ✅ | ✅ | `1:1`, multi-column concat, SQL expressions, `LEFT JOIN`, 1–2 hop **Lookup**, **ValueMap**, **First-Filled**, transforms (`0000-00-00 → NULL`, bool text → `1/0`), `INSERT` / `INSERT IGNORE` / `UPSERT`, canonical CRC32 verification. |
| **Data Transfer (many tables at once, cross-engine)** | ✅ | ✅ | ✅ | ✅ | Into **existing** tables: auto-matched tables/columns, per-table action (`INSERT`, skip duplicates, `UPSERT`, empty + fill), parent-first foreign key order, 1 transaction + CRC32 verification per table. |
| **CSV & Excel (`.xlsx`) Export / Import** | ✅ | ✅ | ✅ | ✅ | Column mapping import & streaming export. |
| **ERD Diagram Preview & SVG Export** | ✅ | ✅ | ✅ | ✅ | Read-only metadata (tables, PK, FK incl. composite & self-references); PostgreSQL per schema. |
| **Side-by-Side LTS Target Provisioner** | ✅ | ✅ | ✅ | — | Docker (Kiri/OrbStack/Docker Desktop), Podman & Native OS; Named Volume, Bind Mount & Ephemeral storage + EOL/LTS catalog. |
| **Upgrade Readiness Audit** | ✅ | ✅ | ✅ | ❌ | PostgreSQL: version direction, extensions missing on target, encoding/collation drift, removed types (`abstime`, `WITH OIDS`), missing PKs, inheritance/UNLOGGED/identity, large objects, C-language base types. MariaDB/MySQL: MyISAM/Aria, `0000-00-00` dates, missing PKs, reserved words, orphan `DEFINER`s, charsets, downgrade checks. |
| **Full Database Clone (Upgrade) & Multi-DB/Schema Merge** | ✅ | ✅ | ✅ | ❌ | PostgreSQL → PostgreSQL Clone: tables, checksummed data, constraints/indexes (btree, GIN, partial, expression, `CHECK`, `DEFERRABLE` FK), `serial → identity`, sequences, views/matviews, functions/triggers, enum/domain/composite/range/base types, aggregates (`normal`, `moving`, `ordered-set`, `hypothetical`), standalone sequences, partitions + partition comments, grants, owners & large objects. Merge: multi-schema → 1 schema in one transaction. |
| **Global Find & Server Monitor** | ✅ | ✅ | ✅ | ❌ | PostgreSQL: search per schema (`pg_catalog`), process list from `pg_stat_activity`, cancel (`pg_cancel_backend`) / terminate (`pg_terminate_backend`). SQLite has no server to monitor. |
| **Visual DB Designer & Object Editor** | ✅ | ✅ | ✅ | ❌ | PostgreSQL: columns (identity, defaults, comments), indexes (btree, hash, GIN, GiST, SP-GiST, BRIN; expression, partial, `INCLUDE`, `WITH`, opclass/`DESC`), **non-blocking `CONCURRENTLY` index create/drop**, foreign keys, View/MatView/Function/Procedure editor (`▶ Run` with `OUT`/`INOUT` & **`RAISE NOTICE`** output). |
| **Schema Diff & Sync** | ✅ | ✅ | ✅ | ❌ | PostgreSQL → PostgreSQL: tables, columns, btree indexes, foreign keys; new tables in FK order, `serial → identity`, single transaction. |
| **SQL Export / Import (`.sql` / `.sql.gz`)** | ✅ | ✅ | ✅ | ❌ | PostgreSQL per schema: schema-agnostic file, atomic single-transaction import, plain `pg_dump` files incl. `COPY`, aggregates & partition comments. |

> **Cross-Engine Note (`MariaDB / MySQL ↔ PostgreSQL ↔ SQLite`)**: Cross-engine migration uses **Custom Transfer** and **Batch Pipelines** into existing target tables (with preflight validation and canonical CRC32 checksum verification), while automated DDL cloning/merging targets `MariaDB ↔ MySQL` and `PostgreSQL → PostgreSQL`.

---

## Reproducible 6-Way Live Benchmarks

All benchmarks below were executed with `--release` (`cargo test --release`) against live Docker containers (**MariaDB 11.8.9**, **MySQL 8.4.13**, and **PostgreSQL 17.12**).

Every reported timing is **end-to-end wall-clock time** and includes:
- Read-only snapshot / source read with half-duplex keyset chunking
- Batched atomic writes (`START TRANSACTION` / `BEGIN` … `COMMIT`)
- Full canonical **CRC32 column & row checksum verification** (`TERVERIFIKASI`)

**Test Machine & Environment:**
- **Hardware**: Apple M4 (10 Cores) · 16 GB RAM
- **OS**: macOS 27.2.1 (`arm64`)
- **Toolchain**: `rustc 1.99.1 (58cf8f9c3 2026-10-13)`
- **Container Runtime**: Kiri `v0.3.0` (`mariadb:11`, `mysql:8.4`, `postgres:17-alpine`)
- **Dataset**: 8-column `bench_orders` table (`INT PK`, `VARCHAR(24)`, UTF-8 + emoji `VARCHAR(80)`, `DECIMAL(12,2)`, `TINYINT(1)`/`BOOLEAN`, `DATE`, `DATETIME`/`TIMESTAMPTZ`, `TEXT` JSON payload, ~230 bytes/row)

### 10,000 Rows (All 8 Scenarios Completed in `1.36 s` Total)

| Direction | Mode | Rows | Duration | Throughput | Verdict |
| :--- | :--- | ---: | ---: | ---: | :--- |
| MariaDB 11 → MySQL 8.4 | Clone DDL + Data | 10,000 | 0.15 s | 65,633 rows/s | `TERVERIFIKASI` |
| MySQL 8.4 → MariaDB 11 | Clone DDL + Data | 10,000 | 0.13 s | 79,940 rows/s | `TERVERIFIKASI` |
| MariaDB 11 → MySQL 8.4 | Direct Transfer | 10,000 | 0.12 s | 80,309 rows/s | `TERVERIFIKASI` |
| MySQL 8.4 → MariaDB 11 | Direct Transfer | 10,000 | 0.10 s | **103,757 rows/s** | `TERVERIFIKASI` |
| MariaDB 11 → PostgreSQL 17 | Cross-Engine | 10,000 | 0.26 s | 39,052 rows/s | `TERVERIFIKASI` |
| PostgreSQL 17 → MariaDB 11 | Cross-Engine | 10,000 | 0.10 s | 97,291 rows/s | `TERVERIFIKASI` |
| MySQL 8.4 → PostgreSQL 17 | Cross-Engine | 10,000 | 0.24 s | 41,960 rows/s | `TERVERIFIKASI` |
| PostgreSQL 17 → MySQL 8.4 | Cross-Engine | 10,000 | 0.12 s | 81,768 rows/s | `TERVERIFIKASI` |

### 50,000 Rows (400,000 Rows Total Across 8 Scenarios in `5.61 s`)

| Direction | Mode | Rows | Duration | Throughput | Verdict |
| :--- | :--- | ---: | ---: | ---: | :--- |
| MariaDB 11 → MySQL 8.4 | Clone DDL + Data | 50,000 | 0.60 s | 83,023 rows/s | `TERVERIFIKASI` |
| MySQL 8.4 → MariaDB 11 | Clone DDL + Data | 50,000 | 0.47 s | 106,758 rows/s | `TERVERIFIKASI` |
| MariaDB 11 → MySQL 8.4 | Direct Transfer | 50,000 | 0.51 s | 98,638 rows/s | `TERVERIFIKASI` |
| MySQL 8.4 → MariaDB 11 | Direct Transfer | 50,000 | 0.44 s | 114,839 rows/s | `TERVERIFIKASI` |
| MariaDB 11 → PostgreSQL 17 | Cross-Engine | 50,000 | 1.26 s | 39,829 rows/s | `TERVERIFIKASI` |
| PostgreSQL 17 → MariaDB 11 | Cross-Engine | 50,000 | 0.43 s | **116,803 rows/s** | `TERVERIFIKASI` |
| MySQL 8.4 → PostgreSQL 17 | Cross-Engine | 50,000 | 1.18 s | 42,285 rows/s | `TERVERIFIKASI` |
| PostgreSQL 17 → MySQL 8.4 | Cross-Engine | 50,000 | 0.55 s | 91,618 rows/s | `TERVERIFIKASI` |

### Reproduce Benchmarks & 6-Way Simulation Locally

```bash
# 6-way edge-case simulation (UTF-8 emoji, JSON, zero-date -> NULL, BLOB/BYTEA, FK, UPSERT, SQLite, Pipeline)
./scripts/simulate-6way.sh

# Full 10k & 50k --release benchmark across MariaDB 11, MySQL 8.4, and PostgreSQL 17
./scripts/benchmark-6way.sh

# Custom row counts (up to 100,000 rows per direction)
BENCH_SIZES="10000 50000 100000" ./scripts/benchmark-6way.sh
```

---

## Data Safety Guarantees

1. **Structural Preflight**: Ensures non-nullable target columns without defaults are mapped and types are compatible before touching data.
2. **Content Analysis (`READ ONLY` Snapshot)**: Scans for `NULL` → `NOT NULL` violations, string truncation overflows, `0000-00-00` dates, and non-numeric strings into numeric targets. Any `error`-level finding blocks execution with 1-click fixes (`Perbaiki ▾`).
3. **Strict Transactional Writes**: Forces strict SQL mode, `foreign_key_checks=1`, and UTC (`+00:00`) session timezone; any batch error triggers a full `ROLLBACK`.
4. **Canonical Checksum Verification**: Compares row counts and per-column / per-row CRC32 checksums across identical snapshots (`TERVERIFIKASI`, `TERVERIFIKASI_KONVERSI`, `JUMLAH_SAJA`, or `TIDAK_COCOK`).
5. **Audit Reports**: Every audit, clone, merge, transfer, export, and import saves a structured JSON report under `~/Library/Application Support/TautDB/reports/` (macOS) or `%APPDATA%\TautDB\reports\` (Windows) with `0600` file permissions.

---

## Build, Install & Auto-Update

Requires **Rust** (`rustup`) and **Tauri CLI v2** (`cargo install tauri-cli --version "^2" --locked`). The frontend in `ui/` uses plain HTML/CSS/JS with no bundler step.

- **Pre-built Installers**: Download the macOS universal `.dmg` (Apple Silicon + Intel x86_64) or Windows `.exe` (NSIS) / `.msi` from [GitHub Releases](https://github.com/kakeru007/TautDB/releases/latest).
- **In-App Updates**: Open **Settings → App Updates → Check for Updates** to download, verify signature, and restart in place.

```bash
cd src-tauri
cargo tauri dev              # Run in development mode
cargo tauri build            # Build macOS (.app/.dmg) or Windows (.exe/.msi) installers
cargo tauri build --target universal-apple-darwin  # Build macOS universal (Apple Silicon + Intel)
../scripts/build-signed.sh   # Signed macOS universal release build (keeps Keychain & Local Network identity)
```

---

## Testing

```bash
# Offline unit tests & strict lints
cd src-tauri
cargo fmt --check
cargo clippy --offline --all-targets --locked -- -D warnings
cargo test --offline --all-targets --locked -- --test-threads=1

# MariaDB 10.1 -> 11.4 integration suite (src/it_tests.rs)
docker run -d --name ads_test_src101 -e MYSQL_ROOT_PASSWORD=testpw -p 127.0.0.1:3391:3306 mariadb:10.1.38
docker run -d --name ads_test_tgt114 -e MARIADB_ROOT_PASSWORD=testpw -p 127.0.0.1:3392:3306 mariadb:11.4
ADS_IT=1 ADS_SRC=127.0.0.1:3391 ADS_TGT=127.0.0.1:3392 ADS_PW=testpw cargo test -- --test-threads=1 --nocapture

# PostgreSQL 13 -> 17 integration suite (it_pg_*)
docker run -d --name pg13 -e POSTGRES_PASSWORD=testpw -p 127.0.0.1:5813:5432 postgres:13-alpine
docker run -d --name pg17 -e POSTGRES_PASSWORD=testpw -p 127.0.0.1:5817:5432 postgres:17-alpine
ADS_PG=127.0.0.1:5813 ADS_PG_TGT=127.0.0.1:5817 ADS_PW=testpw ADS_REQUIRE_PG=1 cargo test --lib --locked it_pg -- --test-threads=1

# Live container provisioning integration test (Named Volume, Bind Mount, Ephemeral)
TAUTDB_PROVISION_IT=1 cargo test --offline --lib --locked provision::tests::it_provision_live_storage_modes -- --nocapture

# End-to-end UI tests (Playwright against examples/ui_bridge.rs)
cd src-tauri && cargo run --example ui_bridge -- 1430 &
node ../tests/ui.test.js
ADS_PG=127.0.0.1:5817 ADS_PW=testpw BRIDGE_PORT=1430 node ../tests/pg.ui.test.js
```

---

## Built with AI assistance

TautDB is built by its maintainer with AI coding assistants, **Google Antigravity (Gemini)** and **Claude**, which help write code, tests, and documentation. Every change goes through a pull request, must pass CI (`fmt`, `clippy -D warnings`, 200+ unit tests, live MariaDB 10.1→11.4 and PostgreSQL 13→17 integration tests, Windows CI, and Playwright E2E), and is merged by the maintainer.

---

## Project Structure (`src-tauri/src/`)

- `lib.rs` — Unified Tauri + test-bridge command `dispatch()`, progress event bus, and exclusive write-job guard.
- `updater.rs` — Signature-verified in-app Auto-Updater with transaction/transfer safety locks.
- `driver/` — Engine dialect & capability abstraction (`mod.rs`), PostgreSQL driver (`pg.rs`), SQLite driver (`sqlite.rs`).
- `db.rs` — MariaDB/MySQL connection pooling, session keepalive/timeouts, metadata inspection, and strict mode.
- `ssh.rs` — Native OpenSSH tunnel manager (`LocalForward`, injection-safe `SSH_ASKPASS`, key/agent auth, cleanup on exit).
- `store.rs` — Connection profiles (groups, marker colors, tags, `read_only`), Keychain / Credential Manager secret storage, `0600` atomic writes, and JSON reports.
- `lock.rs` — macOS Touch ID (`LocalAuthentication`), PBKDF2 app password, idle auto-lock.
- `transfer.rs` — MySQL/MariaDB fast path with O(N) half-duplex keyset chunking, preflight analysis, `Prepared` SQL expressions, and CRC32 verification.
- `xtransfer.rs` — 6-way cross-engine streaming (`MariaDB ↔ MySQL ↔ PostgreSQL ↔ SQLite`) & canonical CRC32 checksum engine.
- `diff.rs` / `diff_pg.rs` — Schema diff/sync for MariaDB/MySQL and PostgreSQL.
- `audit.rs` / `audit_pg.rs` & `lifecycle.rs` — Upgrade compatibility scanners & LTS/EOL catalog (`endoflife.date` + offline fallback).
- `multi.rs` — Data Transfer: plans many tables (matching, foreign key order, safety blocks) on top of the pipeline/transfer engine.
- `clone.rs`, `clone_pg.rs`, `clone_pg_objs.rs`, `merge.rs`, `merge_pg.rs` — Database clone & multi-DB/schema merge across MariaDB/MySQL and PostgreSQL.
- `provision.rs` — Side-by-side LTS staging generator & container manager across Docker (Kiri/OrbStack/Docker Desktop), Podman, and Native OS with Named Volume, Bind Mount, and Ephemeral storage modes.
- `query.rs`, `grid.rs`, `designer.rs`, `designer_pg.rs`, `objects.rs`, `objects_pg.rs`, `objcopy.rs` — SQL editor/execution, safe inline grid edits, visual table/routine designers (`CONCURRENTLY` + `RAISE NOTICE`), views/routines/triggers/events.
- `erd.rs` — ERD diagram metadata (tables, columns, PK, FK for all 4 engines in bulk queries) and SVG export.
- `find.rs`, `monitor.rs`, `dump.rs`, `dump_pg.rs`, `tabular.rs`, `pipeline.rs`, `serverinfo.rs` — Global find, process monitor, `.sql`/`.sql.gz` dump/import, CSV/Excel `.xlsx`, server detail, and batch pipelines.

---

## License

Licensed under the **Apache License, Version 2.0** — see [LICENSE](../LICENSE).
