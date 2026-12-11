//! Audit kompatibilitas sebelum upgrade versi MariaDB (mis. 10.1 -> 10.11 / 11.4).

use crate::db::{self, row_strings, ServerInfo};
use crate::store;
use crate::transfer::Issue;
use mysql::prelude::*;
use mysql::{Conn, Row};
use serde::Serialize;
use std::collections::HashSet;

/// Kata yang menjadi reserved word di MariaDB 10.2+ dan rawan bila dipakai sebagai nama tanpa backtick.
const NEW_RESERVED: &[&str] = &[
    "ROWS",
    "WINDOW",
    "OVER",
    "RECURSIVE",
    "EXCEPT",
    "INTERSECT",
    "OFFSET",
    "RETURNING",
    "ROW_NUMBER",
    "SYSTEM",
    "PERIOD",
    "PORTION",
    "SYSTEM_TIME",
    "VERSIONING",
];

#[derive(Serialize)]
pub struct DbSummary {
    pub name: String,
    pub tables: u64,
    pub views: u64,
    pub routines: u64,
    pub triggers: u64,
    pub events: u64,
    pub rows_estimate: u64,
    pub size_bytes: u64,
    pub engines: Vec<(String, u64)>,
}

#[derive(Serialize)]
pub struct AuditReport {
    pub id: String,
    pub kind: String,
    pub created: String,
    pub source: ServerInfo,
    pub target: Option<ServerInfo>,
    pub databases: Vec<DbSummary>,
    pub issues: Vec<Issue>,
    pub counts: (usize, usize, usize),
    pub report_path: Option<String>,
}

fn rows(conn: &mut Conn, sql: &str, db: &str) -> Vec<Vec<Option<String>>> {
    conn.exec::<Row, _, _>(sql, (db,)).map(|r| r.iter().map(row_strings).collect()).unwrap_or_default()
}

fn s(v: &Option<String>) -> String {
    v.clone().unwrap_or_default()
}

/// Hitung ringkasan temuan, beri id, dan simpan laporan (dipakai audit MariaDB/MySQL dan PostgreSQL).
pub(crate) fn finish(source: ServerInfo, target: Option<ServerInfo>, databases: Vec<DbSummary>, issues: Vec<Issue>) -> AuditReport {
    let counts = (
        issues.iter().filter(|i| i.level == "error").count(),
        issues.iter().filter(|i| i.level == "warn").count(),
        issues.iter().filter(|i| i.level == "info").count(),
    );
    let now = chrono::Local::now();
    let mut rep = AuditReport {
        id: now.format("%Y%m%d_%H%M%S").to_string(),
        kind: "audit".into(),
        created: now.format("%Y-%m-%d %H:%M:%S").to_string(),
        source,
        target,
        databases,
        issues,
        counts,
        report_path: None,
    };
    rep.report_path = store::save_report("audit", &rep.id, &rep);
    rep
}

pub fn run(src_id: &str, dbs: &[String], tgt_id: Option<&str>) -> Result<AuditReport, String> {
    let sc = store::get(src_id)?;
    if sc.engine_kind() == crate::driver::Engine::Postgres {
        let tc = match tgt_id.filter(|t| !t.is_empty()) {
            Some(t) => Some(store::get(t)?),
            None => None,
        };
        return crate::audit_pg::run(&sc, tc.as_ref(), dbs);
    }
    crate::driver::require_mysql_family(&sc, "Audit Upgrade")?;
    let mut src = db::connect(&sc, None)?;
    let source = db::server_info(&mut src)?;
    let mut issues: Vec<Issue> = Vec::new();

    // ---------- Target & versi ----------
    let target = match tgt_id.filter(|t| !t.is_empty()) {
        Some(t) => {
            let tc = store::get(t)?;
            crate::driver::require_mysql_family(&tc, "Audit Upgrade")?;
            let mut tgt = db::connect(&tc, None)?;
            let ti = db::server_info(&mut tgt)?;
            let sv = (source.major, source.minor, source.patch);
            let tv = (ti.major, ti.minor, ti.patch);
            if tv < sv {
                issues.push(Issue::new(
                    "error",
                    "versi",
                    "server",
                    tr!(
                        "Versi tujuan {} lebih LAMA dari sumber {} — downgrade tidak didukung.",
                        "Target version {} is OLDER than source {} — downgrades are not supported.",
                        ti.version,
                        source.version
                    ),
                ));
            } else {
                issues.push(Issue::new("info", "versi", "server", format!("Upgrade {} -> {}.", source.version, ti.version)));
            }
            if source.is_mariadb != ti.is_mariadb {
                issues.push(Issue::new(
                    "warn",
                    "versi",
                    "server",
                    tr!(
                        "Sumber dan tujuan beda vendor (MariaDB vs MySQL): beberapa tipe/fungsi bisa berbeda perilaku.",
                        "Source and target are different vendors (MariaDB vs MySQL): some types/functions may behave differently."
                    ),
                ));
            }
            if !ti.sql_mode.contains("STRICT") {
                issues.push(Issue::new(
                    "info",
                    "sql_mode",
                    "server",
                    tr!(
                        "sql_mode tujuan tidak strict ({}). Studio tetap memaksa strict di sesi transfer.",
                        "Target sql_mode is not strict ({}). TautDB still forces strict mode in transfer sessions.",
                        ti.sql_mode
                    ),
                ));
            }
            Some(ti)
        }
        None => None,
    };
    if !source.sql_mode.contains("STRICT") {
        issues.push(Issue::new("warn", "sql_mode", "server",
            tr!("sql_mode sumber non-strict ('{}'): data lama mungkin berisi nilai yang ditolak versi baru (tanggal 0000, teks terpotong). Lihat temuan per kolom.", "Source sql_mode is non-strict ('{}'): old data may contain values the new version rejects (0000 dates, truncated text). See the per-column findings.", source.sql_mode)));
    }

    // ---------- Definer yang tersedia ----------
    let users: Option<HashSet<String>> = src
        .query::<(String, String), _>("SELECT User, Host FROM mysql.user")
        .ok()
        .map(|v| v.into_iter().map(|(u, h)| format!("{u}@{h}")).collect());
    if users.is_none() {
        issues.push(Issue::new(
            "info",
            "definer",
            "server",
            tr!(
                "Tidak punya akses ke mysql.user — pemeriksaan DEFINER yatim dilewati.",
                "No access to mysql.user — orphaned DEFINER check skipped."
            ),
        ));
    }

    let dbs: Vec<String> = if dbs.is_empty() { db::databases(&mut src)? } else { dbs.to_vec() };
    let mut summaries = Vec::new();

    for d in &dbs {
        let tables = db::tables(&mut src, d)?;
        let base: Vec<_> = tables.iter().filter(|t| t.table_type == "BASE TABLE").collect();
        let mut engines: Vec<(String, u64)> = Vec::new();
        for t in &base {
            match engines.iter_mut().find(|(e, _)| *e == t.engine) {
                Some(slot) => slot.1 += 1,
                None => engines.push((t.engine.clone(), 1)),
            }
            let obj = format!("{d}.{}", t.name);
            if !t.engine.eq_ignore_ascii_case("InnoDB") {
                issues.push(Issue::new(
                    "warn",
                    "engine",
                    &obj,
                    tr!(
                        "Engine {} — tidak transaksional & tanpa foreign key. Disarankan konversi ke InnoDB.",
                        "Engine {} — not transactional and no foreign keys. Converting to InnoDB is recommended.",
                        t.engine
                    ),
                ));
            }
            if matches!(t.row_format.to_uppercase().as_str(), "COMPACT" | "REDUNDANT") {
                issues.push(Issue::new(
                    "info",
                    "row_format",
                    &obj,
                    tr!(
                        "ROW_FORMAT={} — gunakan DYNAMIC di versi baru (batas panjang index & kolom lebih longgar).",
                        "ROW_FORMAT={} — use DYNAMIC on the new version (looser index and column length limits).",
                        t.row_format
                    ),
                ));
            }
            if t.collation.starts_with("latin1") || t.collation.starts_with("utf8_") {
                issues.push(Issue::new(
                    "info",
                    "charset",
                    &obj,
                    tr!(
                        "Collation {} — pertimbangkan utf8mb4 (emoji & karakter 4-byte).",
                        "Collation {} — consider utf8mb4 (emoji and 4-byte characters).",
                        t.collation
                    ),
                ));
            }
            if NEW_RESERVED.contains(&t.name.to_uppercase().as_str()) {
                issues.push(Issue::new(
                    "warn",
                    "reserved",
                    &obj,
                    tr!(
                        "Nama tabel adalah reserved word di versi baru — wajib ditulis dengan backtick di query.",
                        "The table name is a reserved word in the new version — it must be quoted with backticks in queries."
                    ),
                ));
            }
        }

        // Tabel tanpa primary key
        for r in rows(
            &mut src,
            "SELECT t.TABLE_NAME FROM information_schema.TABLES t \
             LEFT JOIN information_schema.TABLE_CONSTRAINTS c ON c.TABLE_SCHEMA=t.TABLE_SCHEMA \
               AND c.TABLE_NAME=t.TABLE_NAME AND c.CONSTRAINT_TYPE='PRIMARY KEY' \
             WHERE t.TABLE_SCHEMA=? AND t.TABLE_TYPE='BASE TABLE' AND c.CONSTRAINT_NAME IS NULL",
            d,
        ) {
            issues.push(Issue::new(
                "warn",
                "primary_key",
                &format!("{d}.{}", s(&r[0])),
                tr!(
                    "Tidak punya PRIMARY KEY — verifikasi & UPSERT kurang presisi, replikasi lambat.",
                    "No PRIMARY KEY — verification and UPSERT are less precise, replication is slow."
                ),
            ));
        }

        // Kolom tanggal dengan default/isi zero date
        for r in rows(
            &mut src,
            "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, IFNULL(COLUMN_DEFAULT,'') FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA=? AND DATA_TYPE IN ('date','datetime','timestamp') \
               AND (COLUMN_DEFAULT LIKE '0000-00-00%' OR IS_NULLABLE='NO')",
            d,
        ) {
            let zero_default = s(&r[4]).starts_with("0000-00-00");
            issues.push(Issue::new(
                if zero_default { "warn" } else { "info" },
                "tanggal",
                &format!("{d}.{}.{}", s(&r[0]), s(&r[1])),
                if zero_default {
                    tr!("{} DEFAULT '{}' — ditolak oleh NO_ZERO_DATE di versi baru. Ubah ke NULL DEFAULT NULL dan pakai transformasi 'Tanggal 0000 -> NULL'.", "{} DEFAULT '{}' — rejected by NO_ZERO_DATE in the new version. Change it to NULL DEFAULT NULL and use the 'Dates 0000-00-00 -> NULL' transform.", s(&r[2]), s(&r[4]))
                } else {
                    tr!("{} NOT NULL — bila berisi '0000-00-00', akan gagal di strict mode.", "{} NOT NULL — fails in strict mode if it contains '0000-00-00'.", s(&r[2]))
                },
            ));
        }

        // Kolom bernama reserved word
        for r in rows(&mut src, "SELECT TABLE_NAME, COLUMN_NAME FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=?", d) {
            if NEW_RESERVED.contains(&s(&r[1]).to_uppercase().as_str()) {
                issues.push(Issue::new(
                    "warn",
                    "reserved",
                    &format!("{d}.{}.{}", s(&r[0]), s(&r[1])),
                    tr!(
                        "Nama kolom adalah reserved word di versi baru — wajib ditulis dengan backtick.",
                        "The column name is a reserved word in the new version — it must be quoted with backticks."
                    ),
                ));
            }
        }

        // Objek program & definer
        let mut count_of = |sql: &str| -> Vec<Vec<Option<String>>> { rows(&mut src, sql, d) };
        let views = count_of("SELECT TABLE_NAME, DEFINER FROM information_schema.VIEWS WHERE TABLE_SCHEMA=?");
        let routines = count_of("SELECT ROUTINE_NAME, DEFINER FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA=?");
        let triggers = count_of("SELECT TRIGGER_NAME, DEFINER FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA=?");
        let events = count_of("SELECT EVENT_NAME, DEFINER FROM information_schema.EVENTS WHERE EVENT_SCHEMA=?");
        if let Some(u) = &users {
            for (kind, list) in [("view", &views), ("routine", &routines), ("trigger", &triggers), ("event", &events)] {
                for r in list.iter() {
                    let def = s(&r[1]).replace('`', "");
                    if !def.is_empty() && !u.contains(&def) {
                        issues.push(Issue::new("warn", "definer", &format!("{d}.{}", s(&r[0])),
                            tr!("DEFINER {def} pada {kind} tidak ada di server — objek akan gagal dieksekusi. Buat user tsb atau ganti DEFINER.", "DEFINER {def} of this {kind} does not exist on the server — the object will fail to run. Create that user or change the DEFINER.")));
                    }
                }
            }
        }
        let prog = views.len() + routines.len() + triggers.len() + events.len();
        if prog > 0 {
            issues.push(Issue::new("info", "objek", d,
                tr!("{} view, {} routine, {} trigger, {} event — centang 'Salin view, routine, trigger & event' di Clone Database agar ikut dipindah (event dibuat nonaktif).", "{} views, {} routines, {} triggers, {} events — tick 'Copy views, routines, triggers & events' in Clone Database to move them too (events are created disabled).",
                    views.len(), routines.len(), triggers.len(), events.len())));
        }

        summaries.push(DbSummary {
            name: d.clone(),
            tables: base.len() as u64,
            views: views.len() as u64,
            routines: routines.len() as u64,
            triggers: triggers.len() as u64,
            events: events.len() as u64,
            rows_estimate: base.iter().map(|t| t.rows_estimate).sum(),
            size_bytes: base.iter().map(|t| t.size_bytes).sum(),
            engines,
        });
    }

    Ok(finish(source, target, summaries, issues))
}
