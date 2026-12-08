//! Detail server untuk panel Koneksi: versi & siklus hidup (perlu upgrade?), variabel penting,
//! isi database, dan temuan kesiapan. Hanya membaca.
//!
//! Aplikasi tidak meng-upgrade server itu sendiri (butuh akses ke mesin server). Upgrade dilakukan
//! mandiri oleh admin; aplikasi merekomendasikan versi tujuan dan memindahkan datanya tanpa rusak
//! (Clone Database / Transfer Kustom ke server versi baru).

use crate::db::{self, row_strings, ServerInfo, SYSTEM_DBS};
use crate::lifecycle::{self, Lifecycle};
use crate::store;
use crate::transfer::Issue;
use mysql::prelude::*;
use mysql::Row;
use serde::Serialize;
use std::collections::BTreeMap;

const VARS: &[&str] = &[
    "version_compile_os",
    "version_compile_machine",
    "innodb_version",
    "default_storage_engine",
    "max_connections",
    "innodb_buffer_pool_size",
    "max_allowed_packet",
    "lower_case_table_names",
    "system_time_zone",
    "time_zone",
    "log_bin",
    "have_ssl",
    "event_scheduler",
    "innodb_file_per_table",
    "datadir",
];

#[derive(Debug, Clone, Serialize, Default)]
pub struct DbStat {
    pub name: String,
    pub charset: String,
    pub collation: String,
    pub tables: u64,
    pub views: u64,
    pub routines: u64,
    pub triggers: u64,
    pub events: u64,
    pub rows_estimate: u64,
    pub size_bytes: u64,
    pub non_innodb: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerDetail {
    pub info: ServerInfo,
    pub lifecycle: Option<Lifecycle>,
    /// true bila status "kritis" atau "segera".
    pub upgrade_needed: bool,
    pub uptime_s: u64,
    pub threads_connected: u64,
    pub variables: BTreeMap<String, String>,
    pub databases: Vec<DbStat>,
    pub engines: Vec<(String, u64)>,
    pub total_size: u64,
    pub total_tables: u64,
    pub findings: Vec<Issue>,
    /// Langkah upgrade mandiri yang disarankan.
    pub upgrade_steps: Vec<String>,
}

fn kv(conn: &mut impl Queryable, sql: &str) -> BTreeMap<String, String> {
    conn.query::<(String, Option<String>), _>(sql)
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v)| (k.to_lowercase(), v.unwrap_or_default()))
        .collect()
}

fn num(v: Option<&String>) -> u64 {
    v.and_then(|s| s.parse().ok()).unwrap_or(0)
}

pub fn detail(conn_id: &str) -> Result<ServerDetail, String> {
    let c = store::get(conn_id)?;
    match c.engine_kind() {
        crate::driver::Engine::Postgres => return crate::driver::pg::server_detail(&c),
        crate::driver::Engine::Sqlite => return crate::driver::sqlite::server_detail(&c),
        crate::driver::Engine::MariaDb | crate::driver::Engine::MySql => {}
    }
    let mut m = db::pooled(&c)?;
    let info = db::server_info(&mut m)?;
    let life = lifecycle::assess_today(info.major, info.minor, info.is_mariadb);

    let names = VARS.iter().map(|v| format!("'{v}'")).collect::<Vec<_>>().join(",");
    let variables = kv(&mut m, &format!("SHOW GLOBAL VARIABLES WHERE Variable_name IN ({names})"));
    let status = kv(&mut m, "SHOW GLOBAL STATUS WHERE Variable_name IN ('Uptime','Threads_connected')");

    // Statistik per database (satu query per jenis objek, bukan per database).
    let sys = SYSTEM_DBS.iter().map(|d| format!("'{d}'")).collect::<Vec<_>>().join(",");
    let mut dbs: BTreeMap<String, DbStat> = BTreeMap::new();
    for d in db::databases(&mut m)? {
        dbs.insert(d.clone(), DbStat { name: d, ..Default::default() });
    }
    let rows: Vec<Row> = m
        .query(format!(
            "SELECT SCHEMA_NAME, DEFAULT_CHARACTER_SET_NAME, DEFAULT_COLLATION_NAME FROM information_schema.SCHEMATA \
             WHERE SCHEMA_NAME NOT IN ({sys})"
        ))
        .unwrap_or_default();
    for r in rows.iter().map(row_strings) {
        if let Some(s) = dbs.get_mut(&r[0].clone().unwrap_or_default()) {
            s.charset = r[1].clone().unwrap_or_default();
            s.collation = r[2].clone().unwrap_or_default();
        }
    }
    let mut engines: BTreeMap<String, u64> = BTreeMap::new();
    let rows: Vec<Row> = m
        .query(format!(
            "SELECT TABLE_SCHEMA, TABLE_TYPE, IFNULL(ENGINE,''), COUNT(*), \
             SUM(IFNULL(DATA_LENGTH,0)+IFNULL(INDEX_LENGTH,0)), SUM(IFNULL(TABLE_ROWS,0)) \
             FROM information_schema.TABLES WHERE TABLE_SCHEMA NOT IN ({sys}) GROUP BY 1, 2, 3"
        ))
        .map_err(db::err)?;
    for r in rows.iter().map(row_strings) {
        let Some(s) = dbs.get_mut(&r[0].clone().unwrap_or_default()) else { continue };
        let n = num(r[3].as_ref());
        if r[1].as_deref() == Some("VIEW") {
            s.views += n;
            continue;
        }
        let engine = r[2].clone().unwrap_or_default();
        s.tables += n;
        s.size_bytes += num(r[4].as_ref());
        s.rows_estimate += num(r[5].as_ref());
        if !engine.eq_ignore_ascii_case("InnoDB") {
            s.non_innodb += n;
        }
        *engines.entry(engine).or_default() += n;
    }
    for (sql, field) in [
        (format!("SELECT ROUTINE_SCHEMA, COUNT(*) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA NOT IN ({sys}) GROUP BY 1"), 0),
        (format!("SELECT TRIGGER_SCHEMA, COUNT(*) FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA NOT IN ({sys}) GROUP BY 1"), 1),
        (format!("SELECT EVENT_SCHEMA, COUNT(*) FROM information_schema.EVENTS WHERE EVENT_SCHEMA NOT IN ({sys}) GROUP BY 1"), 2),
    ] {
        for (d, n) in m.query::<(String, u64), _>(sql).unwrap_or_default() {
            if let Some(s) = dbs.get_mut(&d) {
                match field {
                    0 => s.routines = n,
                    1 => s.triggers = n,
                    _ => s.events = n,
                }
            }
        }
    }
    let databases: Vec<DbStat> = dbs.into_values().collect();
    let total_size = databases.iter().map(|d| d.size_bytes).sum();
    let total_tables = databases.iter().map(|d| d.tables).sum();
    let non_innodb: u64 = databases.iter().map(|d| d.non_innodb).sum();

    // ---------- Temuan ----------
    let mut findings = Vec::new();
    let lvl = match life.status.as_str() {
        "kritis" => "error",
        "segera" => "warn",
        _ => "info",
    };
    findings.push(Issue::new(lvl, "versi", &info.version, life.headline.clone()));
    if non_innodb > 0 {
        findings.push(Issue::new(
            "warn",
            "engine",
            "server",
            format!("{non_innodb} tabel bukan InnoDB (MyISAM/Aria): tanpa transaksi & foreign key. Clone Database bisa mengonversinya ke InnoDB."),
        ));
    }
    if !info.sql_mode.contains("STRICT") {
        findings.push(Issue::new(
            "warn",
            "sql_mode",
            "server",
            "sql_mode tidak strict: data lama mungkin berisi nilai yang ditolak versi baru (tanggal 0000, teks terpotong). Jalankan Audit Upgrade.",
        ));
    }
    if info.charset.starts_with("latin1") || info.charset == "utf8" || info.charset == "utf8mb3" {
        findings.push(Issue::new(
            "info",
            "charset",
            "server",
            format!("Charset server {} — versi baru memakai utf8mb4 (emoji & karakter 4-byte).", info.charset),
        ));
    }
    if variables.get("log_bin").map(|v| v.eq_ignore_ascii_case("OFF")).unwrap_or(false) {
        findings.push(Issue::new(
            "info",
            "backup",
            "server",
            "Binary log mati: pemulihan ke titik waktu tertentu tidak mungkin. Pastikan ada backup penuh sebelum upgrade.",
        ));
    }
    if (info.major, info.minor) < (10, 2) && info.is_mariadb {
        findings.push(Issue::new(
            "info",
            "lompatan",
            "server",
            format!(
                "Lompatan {} → {} melewati banyak seri. Upgrade in-place harus bertahap per seri; memindahkan data ke server baru (Clone Database) lebih aman.",
                life.series, life.recommended
            ),
        ));
    }

    let upgrade_steps = steps(&life, &info);
    Ok(ServerDetail {
        upgrade_needed: matches!(life.status.as_str(), "kritis" | "segera"),
        lifecycle: Some(life),
        uptime_s: num(status.get("uptime")),
        threads_connected: num(status.get("threads_connected")),
        variables,
        databases,
        engines: engines.into_iter().collect(),
        total_size,
        total_tables,
        findings,
        upgrade_steps,
        info,
    })
}

/// Langkah upgrade mandiri (side-by-side) — aplikasi membantu langkah audit, pindah data, & verifikasi.
fn steps(life: &Lifecycle, info: &ServerInfo) -> Vec<String> {
    if life.status == "terbaru" {
        return vec![format!(
            "Server sudah di seri yang direkomendasikan. Cukup pasang rilis patch terbaru {} {}.x.",
            life.vendor, life.series
        )];
    }
    let target = format!("{} {}", life.vendor, life.recommended);
    vec![
        "Backup penuh server lama (mis. mariadb-dump --all-databases --routines --triggers --events) dan simpan di luar server.".into(),
        format!("Siapkan server baru {target} LTS (mesin/kontainer terpisah, port lain). Server lama {} tetap berjalan.", info.version),
        "Tambahkan server baru di menu Koneksi, lalu jalankan Audit Upgrade dengan server lama sebagai sumber dan server baru sebagai tujuan.".into(),
        "Pindahkan data dengan Clone Database (centang konversi InnoDB, tanggal 0000 → NULL, dan salin view/routine/trigger/event). Setiap tabel diverifikasi checksum.".into(),
        "Buat ulang user & hak akses (GRANT) aplikasi di server baru.".into(),
        "Uji aplikasi ke server baru. Saat pindah resmi: hentikan penulisan ke server lama, clone ulang ke database kosong, aktifkan event, arahkan aplikasi ke server baru.".into(),
        "Simpan server lama tanpa diubah sampai server baru terbukti stabil — itulah jalur rollback Anda.".into(),
    ]
}
