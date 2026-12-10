# Security Policy

TautDB connects to production databases and manages credentials, so security reports are treated with top priority.

## Reporting a Vulnerability

**Do not open a public GitHub issue.** Report vulnerabilities privately via
[GitHub → Security → Report a vulnerability](https://github.com/kakeru007/TautDB/security/advisories/new).

Please include: application version, steps to reproduce, impact (for example, unauthorized data modification or credential exposure), and any suggested remediation. Never include real production data.

Response targets: acknowledgement within 3 business days and initial assessment within 7 business days.

## Scope

In scope: the TautDB desktop application (`tautdb/`) and GitHub Actions workflows (`.github/workflows/`).

Examples of in-scope vulnerabilities:
- Data modified or deleted without confirmation, or outside the promised atomic transaction
- Bypassing App Lock or executing database commands while locked
- Credentials or SSH passphrases exposed in files, logs, reports, or shared state
- SQL injection through the visual designer, transfer mappings, filters, or grid edits
- Bypassing TLS certificate verification under *Full Verify* mode or updater signature checks

## Security Controls Implemented

- **OS Credential Vault**: Database passwords and SSH passphrases live in **macOS Keychain** or **Windows Credential Manager**; app lock passwords use PBKDF2-HMAC-SHA256 (210,000 iterations, random salt, tiered lockout).
- **Least-Privilege Local Storage**: App directories use `0700` and configuration/report files are written atomically with `0600` permissions.
- **App Lock**: macOS Touch ID / login password (`LocalAuthentication`) and PBKDF2 password enforcement checked at the backend `dispatch()` layer.
- **Backend Read-Only & Guardrails**: Read-Only profiles force database-level `READ ONLY` transactions (blocking `WITH … DELETE`, `EXPLAIN ANALYZE DELETE`, and writing functions); destructive actions require explicit backend-verified confirmation.
- **Verified TLS & Signed Updates**: Configurable TLS verification (including custom internal CA certificates) and Minisign-verified auto-updates.
