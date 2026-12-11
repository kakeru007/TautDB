<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./tautdb-logo-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="./tautdb-logo.svg">
  <img src="./tautdb-logo.svg" width="240" alt="TautDB — Open Source">
</picture>

**Native Desktop SQL Studio & Lossless Cross-Engine Migration Toolkit**
Built with **Rust + Tauri 2** for **MariaDB · MySQL · PostgreSQL · SQLite**

**English** · [Bahasa Indonesia](./README.id.md)

[![CI](https://github.com/kakeru007/TautDB/actions/workflows/ci.yml/badge.svg)](https://github.com/kakeru007/TautDB/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/kakeru007/TautDB?color=2E9E48&label=Release)](https://github.com/kakeru007/TautDB/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-2E9E48.svg)](../LICENSE)
[![Built with: Rust & Tauri 2](https://img.shields.io/badge/Built%20with-Rust%20%26%20Tauri%202-EE7D1F.svg)](https://v2.tauri.app/)
[![Platform: macOS & Windows](https://img.shields.io/badge/Platform-macOS%20%C2%B7%20Windows%20x64-111111.svg)](https://github.com/kakeru007/TautDB/releases/latest)
[![Built with AI: Google Antigravity & Claude](https://img.shields.io/badge/Built%20with%20AI-Google%20Antigravity%20%26%20Claude-3b5b8c.svg)](#built-with-ai)
[![Support on Trakteer](https://img.shields.io/badge/Support-Trakteer-BE1E2D.svg)](https://trakteer.id/tautDB)
[![Support on SociaBuzz](https://img.shields.io/badge/Support-SociaBuzz-6BB536.svg)](https://sociabuzz.com/tautdb/tribe)

[Download Latest Release](https://github.com/kakeru007/TautDB/releases/latest) · [Feature Matrix](#engine-feature-matrix) · [6-Way Benchmarks](#reproducible-6-way-live-benchmarks) · [Built with AI](#built-with-ai) · [Full Technical README](../tautdb/README.md) · [Support TautDB](#support-tautdb)

<img src="./screenshots/en/transfer-demo.gif" width="900" alt="TautDB transferring 9,000 rows from MariaDB 10.1 to PostgreSQL 17: column mapping, full validation, confirmation, and a Verified identical result with matching per-column CRC32 checksums">

*MariaDB 10.1 → PostgreSQL 17: map columns, validate, transfer in one transaction, verify every row. Sample data.*

</div>

---

## Why TautDB?

Most SQL GUIs only run queries, while ad-hoc migration scripts silently truncate strings, shift `TIMESTAMP` timezones, break `AUTO_INCREMENT` / `IDENTITY` sequences, or leave half-written tables behind on failure.

**TautDB** combines an everyday multi-engine desktop studio with a **strict, transaction-safe, CRC32-verified migration engine** in a lightweight native binary — **no Electron, no JVM, no Docker required to run the app**.

### Key Highlights

- **Lossless Migration & 6-Way Transfer (`MariaDB ↔ MySQL ↔ PostgreSQL ↔ SQLite`)**: Reads sources inside a consistent `READ ONLY` snapshot, validates every row up front (`NULL → NOT NULL`, length overflow, `0000-00-00` dates, type mismatches) with 1-click **Fix** suggestions, writes atomically in `STRICT` + UTC mode, and verifies every column and row with canonical **CRC32 checksums** (`TERVERIFIKASI`).
- **Up to 116,803 rows/s Verified Throughput**: Keyset chunked streaming (`chunk_size_for_col_kinds`), packet-capped batch writes (`≤ 2,000` parameters / `≤ 2 MB`), `TCP keepalive`, and automatic session recovery — **with full atomic transactions and CRC32 checksum verification enabled**.
- **Complete PostgreSQL & MariaDB/MySQL Parity**:
  - **Visual DB Designer**: Columns, defaults, comments, foreign keys, views, materialized views, functions & procedures (`▶ Run` with `OUT`/`INOUT` parameters and PostgreSQL `RAISE NOTICE` output), plus PostgreSQL special indexes (`GIN`, `GiST`, `SP-GiST`, `BRIN`, `HASH`, partial `WHERE`, expressions, `INCLUDE`, `WITH`) and **non-blocking `CREATE/DROP INDEX CONCURRENTLY`**.
  - **Editable Data Grids Everywhere**: Inline editing with old-value optimistic concurrency checks, `+ Row`, `Delete`, **Value / JSON Inspector**, and manual **Start Transaction → Commit / Rollback** inside both SQL Query and the DB Designer **Data tab**.
  - **Safe Side-by-Side Upgrades**: Upgrade Readiness Audit, Database Clone (including PostgreSQL aggregates `ordered-set`/`hypothetical`, partitions & partition comments, composite/range/enum/domain/base types, sequences, triggers, grants, owners, and large objects), Multi-DB / Multi-Schema Merge, Schema Diff & Sync, SQL Export/Import (`.sql`/`.sql.gz` & plain `pg_dump`), Global Find, Server Monitor, ERD Diagram (`SVG` export), and LTS Container Provisioner (**Docker / Kiri / Podman / Native OS**).
- **Cross-Platform Native UX (macOS & Windows)**:
  - **OS-Adaptive Shortcuts & Labels**: Automatically displays `⌘` shortcuts, **Touch ID**, and **macOS Keychain** on macOS, or `Ctrl` / `Alt` / `Shift` shortcuts and **Windows Credential Manager** on Windows.
  - **Built-In Signed Auto-Updater**: Checks GitHub Releases, verifies cryptographic **Minisign** signatures before installing, refuses restart while an SQL transaction or migration job is active, and keeps all connections, credentials, saved queries, and audit reports intact.
  - **Instant Bilingual UI (`EN | ID`)** & Light / Dark / System theme.

### Screenshots

| Cross-engine transfer, verified | Upgrade readiness audit |
| :---: | :---: |
| <img src="./screenshots/en/transfer.png" alt="Transfer result: Verified identical, 9,000 rows, per-column source and target CRC32 checksums all MATCH"> | <img src="./screenshots/en/audit.png" alt="Upgrade readiness audit from MariaDB 10.1 to 11.4: upgradeable with adjustments, per-database summary and findings"> |
| **SQL editor (read-only mode)** | **ERD diagram** |
| <img src="./screenshots/en/query.png" alt="SQL editor running a read-only GROUP BY query with results grid"> | <img src="./screenshots/en/erd.png" alt="ERD of a sample shop database with tables, keys, foreign key relations and a view"> |

All screenshots use a synthetic sample database.

---

## Security-First Architecture

- **Secrets Never Written to Disk**: Database passwords and SSH passphrases live in **macOS Keychain** or **Windows Credential Manager** — connection JSON files are written atomically with `0600` permissions inside `0700` app directories.
- **Backend-Enforced Read-Only Profiles**: Connections marked Read-Only force read-only execution at the database layer (`START TRANSACTION READ ONLY` / `BEGIN TRANSACTION READ ONLY` / `PRAGMA query_only`), blocking `WITH … DELETE`, `EXPLAIN ANALYZE DELETE`, writes, DDL, and kills.
- **App Lock**: macOS **Touch ID / LocalAuthentication** and PBKDF2-HMAC-SHA256 password (210,000 iterations, tiered brute-force backoff) enforced at the backend `dispatch()` gate.
- **Native OpenSSH Tunnel & Verified TLS**: `SSH_ASKPASS` via environment variables (no shell interpolation, safe against special characters on Windows & macOS), plus `Verify CA + Host`, `Verify CA`, or custom internal PEM/DER CA certificates.

---

## Engine Feature Matrix

| Capability | MariaDB | MySQL | PostgreSQL | SQLite | Highlights |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **Connections, Groups, Tags & Read-Only Lock** | ✅ | ✅ | ✅ | ✅ | Keychain / Credential Manager, drag-and-drop groups, TLS & OpenSSH tunnel. |
| **Explorer, Data Tab Edit & Value/JSON Inspector** | ✅ | ✅ | ✅ | ✅ | Optimistic locking, `+ Row`, `Commit`/`Rollback`, >20k chars & binary guardrails. |
| **Multi-Tab SQL Editor, Autocomplete & Formatter** | ✅ | ✅ | ✅ | ✅ | Read-only default, manual Transaction mode, Auto-commit, `DELIMITER` & `$$` support. |
| **Custom Transfer & Batch Pipelines (6-Way)** | ✅ | ✅ | ✅ | ✅ | Multi-col concat, SQL expressions, `LEFT JOIN`, 1–2 hop **Lookup**, **ValueMap**, transforms, **CRC32 verify**. |
| **CSV & Excel (`.xlsx`) Export / Import** | ✅ | ✅ | ✅ | ✅ | Streaming export and interactive column-mapped import. |
| **ERD Diagram & SVG Export** | ✅ | ✅ | ✅ | ✅ | Auto-layout, crow's-foot notation, nullable FK indicators, per-DB saved positions. |
| **LTS Target Provisioner** | ✅ | ✅ | ✅ | — | Docker (Kiri/OrbStack/Docker Desktop), Podman & Native OS with Volume / Bind Mount / Ephemeral. |
| **Visual DB Designer & Object Editor** | ✅ | ✅ | ✅ | ❌ | PG special indexes + **`CONCURRENTLY`**, Views/MatViews/Functions/Procedures + **`RAISE NOTICE`**. |
| **Upgrade Readiness Audit** | ✅ | ✅ | ✅ | ❌ | Version, EOL/LTS status, MyISAM/0000 dates, PG extensions, collation drift, removed types. |
| **Database Clone & Multi-DB/Schema Merge** | ✅ | ✅ | ✅ | ❌ | Atomic table copy, deferred FKs, views/triggers/routines, PG aggregates (`WITHIN GROUP`) & partition comments. |
| **Schema Diff & Sync** | ✅ | ✅ | ✅ | ❌ | FK-ordered table sync, single-transaction PG sync, destructive confirmation gates. |
| **SQL Export / Import (`.sql` / `.sql.gz`)** | ✅ | ✅ | ✅ | ❌ | Packet-safe dumps, embedded CRC32 checksum verification, plain `pg_dump` + `COPY` import. |
| **Global Find & Server Monitor** | ✅ | ✅ | ✅ | ❌ | Schema/data search and live query monitor (`SHOW FULL PROCESSLIST` / `pg_stat_activity`). |

---

## Reproducible 6-Way Live Benchmarks

Executed with `--release` (`cargo test --release`) against live **MariaDB 11.8.9**, **MySQL 8.4.13**, and **PostgreSQL 17.12** containers on Apple M4 (10 Cores · 16 GB RAM · macOS `arm64` · `rustc 1.99.1` · Kiri `v0.3.0`).
Every run includes `READ ONLY` keyset chunked reads, batched atomic writes, and full **CRC32 column & row checksum verification** (`TERVERIFIKASI`).

### 50,000 Rows per Scenario (`400,000` Total Rows Verified in `5.61 s`)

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

Run both the 6-way edge-case simulation and full `10k` / `50k` benchmarks locally:

```bash
cd tautdb
./scripts/simulate-6way.sh
./scripts/benchmark-6way.sh
```

---

## Install & Auto-Update

Download the latest signed release for your OS from [**Releases**](https://github.com/kakeru007/TautDB/releases/latest):

- **macOS (Apple Silicon, macOS 11+)**: Open `.dmg`, drag **TautDB** to **Applications**. On first launch (unsigned Apple Developer ID), open **System Settings → Privacy & Security → Open Anyway**.
- **Windows 10 / 11 (64-bit, x64)**: Run `-setup.exe` (user-level NSIS installer, no admin prompt required) or `.msi`. If SmartScreen appears on first install, click **More info → Run anyway**.
- **Zero-Reinstall Updates**: Once installed, open **Settings → App Updates → Check for Updates** (or let TautDB check on startup) to download, signature-verify, and apply new releases automatically without losing connections or passwords.

---

## Built with AI

TautDB was architected and built through human-directed AI engineering using:

- **Google Antigravity (Gemini)** — end-to-end feature architecture, cross-engine migration & PostgreSQL parity implementation, UI/UX engineering, interactive Playwright E2E automation, security hardening, and release workflows.
- **Claude** — code review, security & completeness audits, PostgreSQL edge-case analysis, and verification workflows.

Every AI-assisted change in this repository is held to strict automated gates before merging into `main`:
- `cargo fmt --check` & `cargo clippy --all-targets --locked -- -D warnings`
- **196+ Rust unit tests** (`cargo test --lib --locked`)
- Live **MariaDB 10.1 → 11.4 + TLS** integration tests, **PostgreSQL 13 → 17** integration tests, **Windows x64** CI builds, and **Playwright E2E UI tests** across Linux CI.

---

## Support TautDB

TautDB is free and open source. If it saves you time, you can support its development:

- [**Trakteer**](https://trakteer.id/tautDB) — QRIS, e-wallets, bank transfer (Indonesia).
- [**SociaBuzz**](https://sociabuzz.com/tautdb/tribe) — for supporters outside Indonesia; available payment methods are shown at checkout.

The current goal is an **Apple Developer ID** so macOS builds can be notarized and install without the *Open Anyway* step. Next is a **Windows code-signing certificate** to remove the SmartScreen warning. Progress is shown on the donation pages.

---

## Repository Structure

```text
tautdb/
  ui/          Zero-bundler frontend (HTML/CSS/JS, adaptive ID/EN i18n & OS shortcuts)
  src-tauri/   Rust backend, engine drivers, cryptographic lock/updater, desktop icons
  scripts/     6-way live simulation, --release benchmarks & macOS signing helper
  tests/       Playwright end-to-end UI test suites (MariaDB & PostgreSQL)
.github/       SHA-pinned CI & Release workflows, PR/Issue templates, Dependabot
```

- **Full technical docs, build & test commands**: [tautdb/README.md](../tautdb/README.md)
- **Contributing**: [CONTRIBUTING.md](../CONTRIBUTING.md) · **Security**: [SECURITY.md](../SECURITY.md) · **Changelog**: [CHANGELOG.md](../CHANGELOG.md) · **License**: [Apache-2.0](../LICENSE) · **Name & logo**: [TRADEMARK.md](../TRADEMARK.md)

The code is Apache-2.0. The license does not cover the **TautDB** name and logo: forks are welcome, but please give a modified build its own name and logo (see [TRADEMARK.md](../TRADEMARK.md)).
