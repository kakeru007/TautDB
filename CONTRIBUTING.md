# Contributing Guide

Thank you for helping improve **TautDB**. Because TautDB connects to and modifies production databases, our workflow prioritizes **code review** and **automated testing** before any code lands on `main`.

## Workflow (GitHub Flow)

```text
issue  →  branch  →  commit  →  Pull Request  →  green CI + review  →  squash merge to main  →  release tag
```

1. **Start from an issue.** Search existing issues or open a new one (*Bug report* / *Feature request*). For larger changes, discuss the design first.
2. **Branch from latest `main`**, keeping one focused topic per branch:

   | Prefix | Purpose | Example |
   | :--- | :--- | :--- |
   | `feat/` | New feature | `feat/export-csv` |
   | `fix/` | Bug fix | `fix/grid-null-decimal` |
   | `docs/` | Documentation | `docs/tls-guide` |
   | `refactor/`, `chore/` | Cleanup, CI, dependencies | `chore/update-tauri` |

   ```bash
   git switch main && git pull
   git switch -c feat/export-csv
   ```

3. **Keep commits small and clear.** First line ≤ 72 characters, imperative verb first, consistent language per PR:
   `Add CSV export for query results` · `Fix NULL handling on DECIMAL grid edits`
4. **Run local checks** (below) before pushing.
5. **Open a Pull Request to `main`** and fill out the PR checklist. Mark as *Draft* while work is still in progress.
6. **CI must pass** and **at least 1 approval** is required (changes on write paths must be reviewed by a code owner — see `.github/CODEOWNERS`).
7. **Squash merge.** Feature branches are deleted automatically after merge.
8. **Releases** are created via version tags (see *Releasing* below).

> `main` must always remain in a releasable state. Never push directly to `main`.

## Sign Your Commits (DCO)

Contributions are accepted under the [Developer Certificate of Origin 1.1](https://developercertificate.org/). By adding a `Signed-off-by` line to a commit, you certify that you wrote the change, or otherwise have the right to submit it, under the project's license ([Apache-2.0](LICENSE)).

Add the line with `-s`:

```bash
git commit -s -m "Add CSV export for query results"
# appends: Signed-off-by: Your Name <you@example.com>
```

- The name and email must match the commit author (`git config user.name` / `user.email`).
- Forgot? Fix the last commit with `git commit --amend -s --no-edit`, or every commit on your branch with `git rebase --signoff main`, then `git push --force-with-lease`.
- CI's **DCO** job checks every commit of a Pull Request. Pull Requests opened by the repository owner and by Dependabot are exempt.
- The DCO keeps the code's licensing clear: the project can keep distributing every contribution under its license.

## Development Environment

Prerequisites: **macOS** or **Windows x64**, [Rust](https://rustup.rs) (stable), Node.js 20+, and Docker (for database integration suites).

```bash
cd tautdb/src-tauri
cargo install tauri-cli --version "^2" --locked   # once
cargo tauri dev                                  # run desktop app in dev mode
```

## Checks Before Pushing

All of these checks run in CI (`.github/workflows/ci.yml`) on every Pull Request:

```bash
cd tautdb/src-tauri
cargo fmt                                              # format Rust code
cargo clippy --all-targets --locked -- -D warnings     # warnings = errors
cargo test --lib --locked -- --test-threads=1          # unit tests

# MariaDB integration tests (10.1 source -> 11.4 target)
docker run -d --name ads_test_src101 -e MYSQL_ROOT_PASSWORD=testpw -p 127.0.0.1:3391:3306 mariadb:10.1.38
docker run -d --name ads_test_tgt114 -e MARIADB_ROOT_PASSWORD=testpw -p 127.0.0.1:3392:3306 mariadb:11.4
ADS_IT=1 ADS_SRC=127.0.0.1:3391 ADS_TGT=127.0.0.1:3392 ADS_PW=testpw cargo test --lib --locked -- --test-threads=1
# optional: ADS_X_PG=127.0.0.1:5417 (PostgreSQL, same password) also runs the MariaDB <-> PostgreSQL column type test

# MariaDB End-to-End UI tests (after starting the test containers above)
cargo run --example ui_bridge -- 1430 &
cd ../tests && npm ci && npx playwright-core install chromium && npm test

# PostgreSQL integration tests (13 source -> 17 target; CI runs this as "Test PostgreSQL")
docker run -d --name ads_pg13 -e POSTGRES_PASSWORD=testpw -e POSTGRES_DB=appdb -p 127.0.0.1:5413:5432 postgres:13-alpine
docker run -d --name ads_pg17 -e POSTGRES_PASSWORD=testpw -e POSTGRES_DB=appdb -p 127.0.0.1:5417:5432 postgres:17-alpine
ADS_REQUIRE_PG=1 ADS_PG=127.0.0.1:5413 ADS_PG_TGT=127.0.0.1:5417 ADS_PW=testpw cargo test --lib --locked it_pg -- --test-threads=1   # 13 -> 17
ADS_REQUIRE_PG=1 ADS_PG=127.0.0.1:5417 ADS_PW=testpw cargo test --lib --locked it_pg -- --test-threads=1                              # 17 -> 17

# PostgreSQL End-to-End UI tests (Designer, Clone, Audit, Export/Import); ensure port 1437 is free first
cargo run --example ui_bridge -- 1437 &
cd ../tests && ADS_PG=127.0.0.1:5417 ADS_PW=testpw BRIDGE_PORT=1437 node pg.ui.test.js && \
  ADS_PG=127.0.0.1:5417 ADS_PW=testpw BRIDGE_PORT=1437 node pg.clone.ui.test.js && \
  ADS_PG=127.0.0.1:5417 ADS_PW=testpw BRIDGE_PORT=1437 node pg.dump.ui.test.js
```

Without `ADS_PG`, PostgreSQL integration tests are skipped. Setting `ADS_REQUIRE_PG=1` makes the guard test fail if the server is unreachable so tests are never silently skipped in CI.

## Data Safety Rules (Mandatory for Write Paths)

Modules including `transfer.rs`, `xtransfer.rs`, `clone.rs`, `clone_pg.rs`, `merge.rs`, `merge_pg.rs`, `designer.rs`, `designer_pg.rs`, `grid.rs`, `query.rs`, `objects.rs`, `objects_pg.rs`, `dump.rs`, `dump_pg.rs`, and `lock.rs` guard production data. Changes here **must preserve** these guarantees and include tests:

- Source reads run inside `READ ONLY` transactions / consistent snapshots.
- Target write sessions enforce strict SQL mode and `foreign_key_checks=1` — invalid values are rejected, never silently truncated.
- Data modifications are atomic: failures trigger `ROLLBACK`, and migrations verify results via checksums.
- Destructive actions (`DROP`, `TRUNCATE`, `DELETE`/`UPDATE` without `WHERE`, dropping columns) require explicit confirmation **checked in the backend**, not only in the UI.
- SQL generated from user input or visual designers must quote all identifiers cleanly, bind values cleanly, and validate expressions.
- When locked (`lock::is_locked()`), `dispatch()` rejects all commands except lock status & unlock.
- Passwords live exclusively in OS credential storage (**macOS Keychain** / **Windows Credential Manager**) and are never written to JSON files, logs, reports, or tests.

## Data & Secrets

- Never commit `.env` files, SQL dumps, database backups, credentials, or production hostnames/IPs. The root `.gitignore` uses a whitelist pattern so local scratch files are never accidentally staged.
- Use synthetic fixture data in tests. Redact sensitive info from screenshots and issue attachments.
- Found a security issue? Follow [SECURITY.md](SECURITY.md) instead of opening a public issue.

## Releasing (Maintainers)

Versions follow [SemVer](https://semver.org): `MAJOR.MINOR.PATCH`.

1. Open a `chore/release-x.y.z` PR that:
   - bumps `version` in `tautdb/src-tauri/Cargo.toml`, `tautdb/src-tauri/Cargo.lock`, and `tautdb/src-tauri/tauri.conf.json`,
   - moves entries from `## [Belum dirilis]` in `CHANGELOG.md` under the new version heading.
2. After the PR is merged: `git tag vX.Y.Z && git push origin vX.Y.Z`.
3. The **Release** workflow builds universal macOS (`.app`, `.dmg`, `.app.tar.gz` for Apple Silicon + Intel) and Windows x64 (`.exe`, `.msi`), signs updater artifacts with Minisign, generates `latest.json`, and creates a Draft GitHub Release.
4. *(Optional, for stable macOS Keychain identity)* On the maintainer's Mac: `tautdb/scripts/build-signed.sh --upload vX.Y.Z`. This rebuilds the universal macOS bundle with the local self-signed code-signing certificate, re-signs `.app.tar.gz` for the updater, updates the macOS `latest.json` entries, and replaces the macOS assets in the draft. Run it after the Release workflow has finished; the draft is updated only if the output ends with `✓ Selesai`. Review the draft and click **Publish release**.

### Local macOS Signing

Ad-hoc builds (`signingIdentity: "-"`) receive a new identity on every build, causing macOS to re-prompt for Keychain access on updates. Signing locally with a fixed self-signed certificate lets **Always Allow** persist across future versions.

The script builds a universal binary (Apple Silicon + Intel). Install both Rust targets once before building:

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
```

Create the certificate **once** on the maintainer's Mac:

1. Open **Keychain Access** → *Certificate Assistant* → *Create a Certificate…*
2. Name: `TautDB` · Identity Type: *Self Signed Root* · Certificate Type: *Code Signing* → *Create*.
3. Double-click the certificate → *Trust* → *Code Signing: Always Trust*.
4. Verify: `security find-identity -p codesigning` lists `"TautDB"`.

Keep this private key **strictly local** (never export or upload it to CI). Note that a self-signed certificate preserves Keychain identity across upgrades, while first-run macOS Gatekeeper still prompts until signed with an Apple Developer ID.

### Auto-Updater Keys

TautDB checks `latest.json` from the latest published GitHub Release and verifies downloaded installers using the public key embedded in `tautdb/src-tauri/tauri.conf.json` (`plugins.updater.pubkey`). This is separate from macOS code signing:

- Generate once via `cargo tauri signer generate -w ~/.tauri/tautdb.key` (never commit the private key).
- Store in GitHub Actions secrets as `TAURI_SIGNING_PRIVATE_KEY` (and optional `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`).
- The repository must remain **public** so `releases/latest/download/latest.json` is reachable without authentication tokens.

## Code Review Expectations

Reviewers check correctness, data safety guarantees (PR template checklist), adequate test coverage, clear bilingual UI/error messages (`ID | EN`), and matching documentation/Guide updates.

Backend messages that users see (findings, verification summaries, read-only reasons) are written with `tr!("Indonesian text", "English text", args…)` from `src/i18n.rs`. The UI sends the active language with the `set_lang` command, and Indonesian stays the default. Do not make UI logic depend on the wording of a backend message; return a code or a field instead.
