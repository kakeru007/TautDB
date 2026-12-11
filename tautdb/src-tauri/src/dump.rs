//! Export database ke file `.sql` / `.sql.gz` dan import file SQL ke database.
//!
//! Export:
//! - Seluruh pembacaan di dalam `START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY` (tabel InnoDB konsisten).
//! - Foreign key dilepas dari CREATE TABLE dan ditulis sebagai `ALTER TABLE … ADD` setelah semua data, sehingga
//!   file bisa dimuat dengan `foreign_key_checks=1` dan server memvalidasi seluruh data saat FK dipasang.
//! - View/routine/trigger/event (opsional) ditulis paling akhir: trigger tidak menyala saat data dimuat.
//! - Per tabel dicatat baris `-- ADS-VERIFY {json}` berisi jumlah baris + checksum CRC32 per kolom & per baris
//!   (ekspresi sama dengan verifikasi Transfer). Import memakai catatan ini untuk membuktikan data identik.
//! - File ditulis ke `<path>.part` (izin 0600) lalu di-rename; export gagal/dibatalkan tidak meninggalkan file setengah jadi.
//!
//! Import:
//! - File dibaca statement demi statement (streaming, aman untuk file besar; `.gz` dideteksi otomatis).
//! - Sesi tujuan: STRICT_ALL_TABLES + foreign_key_checks=1. Bila file mengubah sql_mode, strict dipasang lagi
//!   sebelum statement data berikutnya; bila file mematikan foreign_key_checks, hal itu dicatat sebagai peringatan.
//! - `USE`, `CREATE/DROP/ALTER DATABASE` dilewati: semua isi masuk ke database yang dipilih.
//! - Statement berisiko (DROP, TRUNCATE, DELETE tanpa WHERE, …) hanya dijalankan dengan `confirm_destructive`.
//! - Import TIDAK atomik (DDL MariaDB selalu auto-commit) — gunakan database kosong.

use crate::clone::{self, CloneSpec, TableResult};
use crate::db::{self, fq, q};
use crate::objcopy;
use crate::query;
use crate::store;
use crate::transfer::{self, Issue, Progress};
use mysql::prelude::*;
use mysql::{Conn, Row, Value};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// Batas kira-kira panjang satu statement INSERT di file (di bawah max_allowed_packet MariaDB 10.1 = 4 MB).
pub(crate) const MAX_STMT: usize = 1 << 20;
/// Batas jumlah error statement yang disimpan di laporan (jumlah total tetap dihitung).
pub(crate) const MAX_ERRORS: usize = 200;

fn yes() -> bool {
    true
}

// --------------------------------------------------------------------------
// Spesifikasi & laporan
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct ExportSpec {
    pub conn: String,
    pub db: String,
    /// Path file tujuan (absolut), berakhiran `.sql` atau `.sql.gz` (gzip).
    pub path: String,
    /// Kosong = semua tabel.
    #[serde(default)]
    pub tables: Vec<String>,
    #[serde(default = "yes")]
    pub structure: bool,
    #[serde(default = "yes")]
    pub data: bool,
    /// View, function, procedure, trigger & event.
    #[serde(default)]
    pub objects: bool,
    /// PostgreSQL: tulis perintah pindah owner (hanya berlaku bila role ada di tujuan).
    #[serde(default)]
    pub owners: bool,
    /// PostgreSQL: sertakan semua large object database (isi, owner, hak akses).
    #[serde(default)]
    pub large_objects: bool,
    /// Tulis `DROP TABLE IF EXISTS` sebelum CREATE TABLE (import menimpa tabel yang ada).
    #[serde(default)]
    pub drop_tables: bool,
    /// Hitung checksum per tabel untuk verifikasi saat import.
    #[serde(default = "yes")]
    pub verify: bool,
    /// File sudah ada: harus dikonfirmasi untuk ditimpa.
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImportSpec {
    pub conn: String,
    pub db: String,
    pub path: String,
    /// Buat database tujuan bila belum ada.
    #[serde(default)]
    pub create_db: bool,
    /// Berhenti di error pertama (default). false = lanjutkan & catat semua error.
    #[serde(default = "yes")]
    pub stop_on_error: bool,
    /// Izinkan statement berisiko di file (DROP, TRUNCATE, DELETE tanpa WHERE, …).
    #[serde(default)]
    pub confirm_destructive: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StmtError {
    pub line: u64,
    pub sql: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct DumpReport {
    pub id: String,
    /// "export" | "import"
    pub kind: String,
    pub started: String,
    pub finished: String,
    pub duration_ms: u128,
    pub conn: String,
    pub db: String,
    pub path: String,
    /// Ukuran file (byte).
    pub bytes: u64,
    pub compressed: bool,
    /// Export: tabel yang ditulis. Import: hasil verifikasi per tabel.
    pub tables: Vec<TableResult>,
    /// Export: objek program yang ditulis (`verdict` = jenis objek).
    pub objects: Vec<TableResult>,
    /// Export: jumlah foreign key yang ditulis.
    pub foreign_keys: u64,
    /// Export: statement yang ditulis. Import: statement yang berhasil dijalankan.
    pub statements: u64,
    /// Import: statement gagal.
    pub failed: u64,
    /// Import: statement yang dilewati (USE / CREATE DATABASE / …).
    pub skipped: u64,
    /// Export: baris yang ditulis. Import: baris yang terpengaruh statement data.
    pub rows: u64,
    pub errors: Vec<StmtError>,
    pub issues: Vec<Issue>,
    /// Import: file punya catatan checksum dan semua tabel terverifikasi identik.
    pub verified: bool,
    pub summary: String,
    pub ok: bool,
    pub report_path: Option<String>,
}

pub(crate) fn new_report(kind: &str, conn: &str, db: &str, path: &str) -> DumpReport {
    let now = chrono::Local::now();
    DumpReport {
        id: format!("{}_{}", now.format("%Y%m%d_%H%M%S"), db),
        kind: kind.into(),
        started: now.format("%Y-%m-%d %H:%M:%S").to_string(),
        conn: conn.into(),
        db: db.into(),
        path: path.into(),
        ..Default::default()
    }
}

pub(crate) fn finalize(rep: &mut DumpReport, t0: Instant) {
    rep.duration_ms = t0.elapsed().as_millis();
    rep.finished = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    rep.report_path = store::save_report(&rep.kind.clone(), &rep.id, rep);
}

/// Catatan verifikasi satu tabel di file export (`-- ADS-VERIFY {json}`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub table: String,
    pub rows: u64,
    pub columns: Vec<String>,
    pub classes: Vec<String>,
    /// Checksum per kolom (urut `columns`) lalu checksum per baris di posisi terakhir.
    pub checksums: Vec<String>,
}

pub(crate) const TAG_DUMP: &str = "-- ADS-DUMP ";
pub(crate) const TAG_VERIFY: &str = "-- ADS-VERIFY ";

// --------------------------------------------------------------------------
// Validasi path
// --------------------------------------------------------------------------

pub(crate) fn is_gz_name(path: &str) -> bool {
    path.to_lowercase().ends_with(".gz")
}

pub(crate) fn check_export_path(path: &str, overwrite: bool) -> Result<PathBuf, String> {
    let p = PathBuf::from(path.trim());
    if path.trim().is_empty() {
        return Err(tr!("Pilih lokasi file export dulu.", "Choose an export file location first."));
    }
    if !p.is_absolute() {
        return Err(tr!(
            "Path file harus lengkap (absolut), mis. /Users/nama/Downloads/db.sql.",
            "The file path must be complete (absolute), e.g. /Users/name/Downloads/db.sql."
        ));
    }
    let lower = path.to_lowercase();
    if !(lower.ends_with(".sql") || lower.ends_with(".sql.gz")) {
        return Err(tr!("Nama file export harus berakhiran .sql atau .sql.gz.", "The export file name must end in .sql or .sql.gz."));
    }
    match p.parent() {
        Some(d) if d.is_dir() => {}
        _ => {
            return Err(tr!(
                "Folder tujuan tidak ditemukan: {}",
                "Target folder not found: {}",
                p.parent().map(|d| d.display().to_string()).unwrap_or_default()
            ))
        }
    }
    if p.is_dir() {
        return Err(tr!("Path tersebut adalah folder, bukan file.", "That path is a folder, not a file."));
    }
    if p.exists() && !overwrite {
        return Err(tr!("FILE_EXISTS: File {} sudah ada.", "FILE_EXISTS: File {} already exists.", p.display()));
    }
    Ok(p)
}

pub(crate) fn check_import_path(path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path.trim());
    if path.trim().is_empty() {
        return Err(tr!("Pilih file SQL yang akan di-import dulu.", "Choose the SQL file to import first."));
    }
    if !p.is_file() {
        return Err(tr!("File tidak ditemukan: {}", "File not found: {}", p.display()));
    }
    Ok(p)
}

// --------------------------------------------------------------------------
// Nilai → literal SQL
// --------------------------------------------------------------------------

/// String literal dengan escape backslash ala mysqldump (file selalu menghapus NO_BACKSLASH_ESCAPES dari sql_mode).
pub fn quote_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\0' => out.push_str("\\0"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\x1a' => out.push_str("\\Z"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

fn hex(b: &[u8]) -> String {
    if b.is_empty() {
        return "''".into();
    }
    let mut s = String::with_capacity(2 + b.len() * 2);
    s.push_str("0x");
    for x in b {
        s.push_str(&format!("{x:02X}"));
    }
    s
}

fn plain_number(b: &[u8]) -> bool {
    !b.is_empty() && b.iter().all(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E'))
}

/// Cara menulis nilai sebuah kolom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lit {
    /// Biner / BIT / spasial → heksadesimal.
    Hex,
    /// Angka → apa adanya (bila memang berbentuk angka).
    Num,
    /// Lainnya → string literal.
    Str,
}

pub fn lit_kind(c: &db::ColInfo) -> Lit {
    const SPATIAL: [&str; 8] =
        ["geometry", "point", "linestring", "polygon", "multipoint", "multilinestring", "multipolygon", "geometrycollection"];
    if c.class == "bin" || c.data_type == "bit" || SPATIAL.contains(&c.data_type.as_str()) {
        Lit::Hex
    } else if c.class == "num" {
        Lit::Num
    } else {
        Lit::Str
    }
}

pub fn sql_value(v: &Value, kind: Lit) -> String {
    match v {
        Value::NULL => "NULL".into(),
        Value::Bytes(b) => match kind {
            Lit::Hex => hex(b),
            Lit::Num if plain_number(b) => String::from_utf8_lossy(b).into_owned(),
            _ => match std::str::from_utf8(b) {
                Ok(s) => quote_str(s),
                Err(_) => hex(b),
            },
        },
        Value::Int(i) => i.to_string(),
        Value::UInt(u) => u.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Double(d) => d.to_string(),
        other => other.as_sql(false),
    }
}

// --------------------------------------------------------------------------
// Penulis file (polos / gzip), dengan hitungan byte
// --------------------------------------------------------------------------

enum Out {
    Plain(BufWriter<File>),
    Gz(flate2::write::GzEncoder<BufWriter<File>>),
}

pub(crate) struct Sink {
    out: Out,
    pub(crate) statements: u64,
}

impl Sink {
    pub(crate) fn create(path: &Path, gz: bool) -> Result<Self, String> {
        let mut o = fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600); // file berisi data: hanya pemilik yang boleh membaca
        }
        let f = o.open(path).map_err(|e| tr!("Gagal membuat file {}: {e}", "Failed to create file {}: {e}", path.display()))?;
        let w = BufWriter::with_capacity(1 << 20, f);
        let out = if gz { Out::Gz(flate2::write::GzEncoder::new(w, flate2::Compression::default())) } else { Out::Plain(w) };
        Ok(Sink { out, statements: 0 })
    }
    pub(crate) fn w(&mut self, s: &str) -> Result<(), String> {
        let r = match &mut self.out {
            Out::Plain(w) => w.write_all(s.as_bytes()),
            Out::Gz(w) => w.write_all(s.as_bytes()),
        };
        r.map_err(|e| tr!("Gagal menulis file: {e}", "Failed to write file: {e}"))
    }
    /// Tulis satu statement (diakhiri `;` + baris baru).
    pub(crate) fn stmt(&mut self, s: &str) -> Result<(), String> {
        self.statements += 1;
        self.w(s)?;
        self.w(";\n")
    }
    pub(crate) fn finish(self) -> Result<(), String> {
        let r = match self.out {
            Out::Plain(mut w) => w.flush().and_then(|_| w.get_ref().sync_all()),
            Out::Gz(g) => g.finish().and_then(|mut w| w.flush().and_then(|_| w.get_ref().sync_all())),
        };
        r.map_err(|e| tr!("Gagal menyelesaikan file: {e}", "Failed to finish the file: {e}"))
    }
}

pub(crate) fn part_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

// --------------------------------------------------------------------------
// Export
// --------------------------------------------------------------------------

/// Spesifikasi clone "netral" agar `adapt_ddl` hanya melepas foreign key tanpa mengubah DDL lain.
fn neutral_clone_spec() -> CloneSpec {
    CloneSpec {
        copy_owner: false,
        copy_large_objects: false,
        src_conn: String::new(),
        src_db: String::new(),
        tgt_conn: String::new(),
        tgt_db: String::new(),
        tables: vec![],
        convert_innodb: false,
        fix_zero_dates: false,
        row_format_dynamic: false,
        to_utf8mb4: false,
        existing: String::new(),
        confirm_drop: false,
        copy_objects: false,
    }
}

/// Header sesi file: utf8mb4, UTC (nilai TIMESTAMP tidak bergeser), tanpa NO_BACKSLASH_ESCAPES (literal di file
/// memakai escape backslash) dan dengan NO_AUTO_VALUE_ON_ZERO (id 0 tetap 0). STRICT yang sudah aktif dipertahankan.
const SESSION_HEADER: [&str; 3] = [
    "SET NAMES utf8mb4",
    "SET time_zone = '+00:00'",
    "SET SESSION sql_mode = TRIM(BOTH ',' FROM CONCAT(REPLACE(CONCAT(',', @@SESSION.sql_mode, ','), ',NO_BACKSLASH_ESCAPES,', ','), ',NO_AUTO_VALUE_ON_ZERO'))",
];

/// MariaDB/MySQL atau PostgreSQL; true bila PostgreSQL.
fn require_dump_engine(c: &store::ConnConfig, feature: &str) -> Result<bool, String> {
    if c.engine_kind() == crate::driver::Engine::Postgres {
        return Ok(true);
    }
    crate::driver::require_mysql_family(c, feature)?;
    Ok(false)
}

pub fn export(spec: &ExportSpec, job: &str, progress: &dyn Fn(Progress)) -> Result<DumpReport, String> {
    let path = check_export_path(&spec.path, spec.overwrite)?;
    if !spec.structure && !spec.data && !spec.objects {
        return Err(tr!(
            "Pilih minimal satu isi export: struktur, data, atau objek program.",
            "Choose at least one thing to export: structure, data, or program objects."
        ));
    }
    let c = store::get(&spec.conn)?;
    let pg = require_dump_engine(&c, "Export SQL Dump")?;
    let mut rep = new_report("export", &c.name, &spec.db, &path.to_string_lossy());
    rep.compressed = is_gz_name(&spec.path);
    let t0 = Instant::now();
    let part = part_path(&path);
    let done = if pg {
        crate::dump_pg::export_inner(spec, &c, &part, job, progress, &mut rep)
    } else {
        export_inner(spec, &c, &part, job, progress, &mut rep)
    };
    match done {
        Ok(()) => match fs::rename(&part, &path) {
            Ok(()) => rep.bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
            Err(e) => {
                let _ = fs::remove_file(&part);
                rep.issues.push(Issue::new("error", "file", &spec.path, tr!("Gagal menyimpan file: {e}", "Failed to save file: {e}")));
            }
        },
        Err(e) => {
            let _ = fs::remove_file(&part);
            rep.issues.push(Issue::new("error", "export", &spec.db, e));
        }
    }
    let failed_objs = rep.objects.iter().filter(|o| o.status == "gagal").count();
    rep.ok = !rep.issues.iter().any(|i| i.level == "error");
    rep.summary = if rep.ok {
        tr!(
            "{} tabel ({} baris), {} foreign key, {} objek program ditulis ke file{}.{}",
            "{} tables ({} rows), {} foreign keys, {} program objects written to the file{}.{}",
            rep.tables.len(),
            rep.rows,
            rep.foreign_keys,
            rep.objects.len() - failed_objs,
            if rep.compressed { " (gzip)" } else { "" },
            if failed_objs > 0 {
                tr!(
                    " {failed_objs} objek gagal dibaca — lihat daftar objek.",
                    " {failed_objs} objects could not be read — see the object list."
                )
            } else {
                String::new()
            }
        )
    } else {
        tr!("Export gagal — file tidak dibuat.", "Export failed — no file was created.")
    };
    if failed_objs > 0 {
        rep.ok = false;
    }
    finalize(&mut rep, t0);
    Ok(rep)
}

fn export_inner(
    spec: &ExportSpec,
    c: &store::ConnConfig,
    part: &Path,
    job: &str,
    progress: &dyn Fn(Progress),
    rep: &mut DumpReport,
) -> Result<(), String> {
    let mut src = db::connect(c, Some(&spec.db))?;
    let _running = transfer::Running::new(&[(c, src.connection_id())]);
    let info = db::server_info(&mut src)?;
    transfer::begin_snapshot(&mut src)?;

    let all = db::tables(&mut src, &spec.db)?;
    let base: Vec<&db::TableInfo> = all.iter().filter(|t| t.table_type == "BASE TABLE").collect();
    for t in &spec.tables {
        if !base.iter().any(|b| &b.name == t) {
            return Err(tr!("Tabel `{t}` tidak ada di database {}.", "Table `{t}` does not exist in database {}.", spec.db));
        }
    }
    let list: Vec<&db::TableInfo> = base.into_iter().filter(|t| spec.tables.is_empty() || spec.tables.contains(&t.name)).collect();
    if list.is_empty() && !spec.objects {
        return Err(tr!("Database tidak punya tabel untuk di-export.", "The database has no tables to export."));
    }
    let has_myisam = list.iter().any(|t| !t.engine.eq_ignore_ascii_case("InnoDB") && !t.engine.is_empty());
    if has_myisam && spec.data {
        rep.issues.push(Issue::new(
            "warn",
            "snapshot",
            &spec.db,
            tr!(
                "Ada tabel non-InnoDB (mis. MyISAM): snapshot transaksi tidak berlaku untuknya. Pastikan tidak ada yang menulis \
             ke database selama export — checksum di file akan menunjukkan bila data berubah.",
                "There are non-InnoDB tables (e.g. MyISAM): the transaction snapshot does not cover them. Make sure nothing writes \
             to the database during the export — the checksums in the file will show if data changed."
            ),
        ));
    }

    let mut out = Sink::create(part, is_gz_name(&spec.path))?;
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let header = serde_json::json!({
        "version": 1, "db": spec.db, "server": info.version, "created": now,
        "structure": spec.structure, "data": spec.data, "objects": spec.objects, "tables": list.len(),
    });
    out.w(&format!(
        "-- TautDB — export database `{}`\n-- Server : {} ({})\n-- Waktu  : {now}\n-- Isi    : {}\n\
         -- Import : pilih database tujuan; foreign key dipasang setelah semua data, objek program paling akhir.\n{TAG_DUMP}{header}\n\n",
        spec.db,
        c.name,
        info.version,
        [("struktur", spec.structure), ("data", spec.data), ("objek program", spec.objects)]
            .iter()
            .filter(|(_, on)| *on)
            .map(|(n, _)| *n)
            .collect::<Vec<_>>()
            .join(", "),
    ))?;
    for s in SESSION_HEADER {
        out.stmt(s)?;
    }
    out.w("\n")?;

    if spec.structure && spec.drop_tables && !list.is_empty() {
        out.w("-- Hapus tabel lama (foreign_key_checks dimatikan hanya selama DROP)\n")?;
        out.stmt("SET @ads_fk = @@SESSION.foreign_key_checks")?;
        out.stmt("SET SESSION foreign_key_checks = 0")?;
        for t in &list {
            out.stmt(&format!("DROP TABLE IF EXISTS {}", q(&t.name)))?;
        }
        out.stmt("SET SESSION foreign_key_checks = @ads_fk")?;
        out.w("\n")?;
    }

    let neutral = neutral_clone_spec();
    let total = list.len() as u64;
    let mut pending_fks: Vec<(String, String)> = Vec::new();
    for (i, t) in list.iter().enumerate() {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
        }
        let label = format!("[{}/{}] {}", i + 1, total, t.name);
        progress(Progress { job: job.into(), stage: "tabel".into(), done: i as u64, total, message: label.clone() });
        let mut res = TableResult { table: t.name.clone(), status: "ok".into(), ..Default::default() };
        out.w(&format!("--\n-- Tabel {}\n--\n", q(&t.name)))?;
        if spec.structure {
            let row: Option<(String, String)> = src.query_first(format!("SHOW CREATE TABLE {}", fq(&spec.db, &t.name))).map_err(db::err)?;
            let (_, ddl) = row.ok_or_else(|| format!("SHOW CREATE TABLE {} kosong.", t.name))?;
            let (ddl, fks) = clone::adapt_ddl(&ddl, &neutral);
            out.stmt(&ddl)?;
            res.ddl = ddl;
            for fk in fks {
                pending_fks.push((t.name.clone(), fk));
            }
        }
        if spec.data {
            let (rows, manifest) = export_table_data(&mut src, &mut out, &spec.db, t, spec.verify, job, &label, progress)?;
            res.rows = rows;
            rep.rows += rows;
            res.message = tr!("{rows} baris", "{rows} rows");
            if let Some(m) = manifest {
                if m.rows != rows {
                    res.status = "peringatan".into();
                    res.message.push_str(&tr!(
                        " — jumlah baris berubah selama export ({} saat checksum). Tabel non-InnoDB sedang ditulis?",
                        " — row count changed during the export ({} at checksum time). Is a non-InnoDB table being written?",
                        m.rows
                    ));
                } else {
                    res.message.push_str(" · checksum dicatat");
                }
                res.verdict = "CHECKSUM".into();
                out.w(&format!("{TAG_VERIFY}{}\n", serde_json::to_string(&m).map_err(|e| e.to_string())?))?;
            }
        } else {
            res.message = "struktur saja".into();
        }
        out.w("\n")?;
        rep.tables.push(res);
    }

    if !pending_fks.is_empty() {
        out.w("--\n-- Foreign key (dipasang setelah semua data: server memvalidasi seluruh baris)\n--\n")?;
        for (t, fk) in &pending_fks {
            out.stmt(&format!("ALTER TABLE {} ADD {fk}", q(t)))?;
        }
        rep.foreign_keys = pending_fks.len() as u64;
        out.w("\n")?;
    }

    if spec.objects {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
        }
        progress(Progress { job: job.into(), stage: "objek".into(), done: total, total, message: "Objek program…".into() });
        export_objects(&mut src, &mut out, &spec.db, rep)?;
    }

    let _ = src.query_drop("COMMIT");
    out.w(&format!("-- Selesai: {} tabel, {} baris.\n", rep.tables.len(), rep.rows))?;
    rep.statements = out.statements;
    out.finish()?;
    progress(Progress { job: job.into(), stage: "selesai".into(), done: total, total, message: "Selesai".into() });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn export_table_data(
    src: &mut Conn,
    out: &mut Sink,
    db_name: &str,
    t: &db::TableInfo,
    verify: bool,
    job: &str,
    label: &str,
    progress: &dyn Fn(Progress),
) -> Result<(u64, Option<Manifest>), String> {
    let cols: Vec<db::ColInfo> = db::columns(src, db_name, &t.name)?.into_iter().filter(|c| !c.is_generated()).collect();
    if cols.is_empty() {
        return Ok((0, None));
    }
    let col_list = cols.iter().map(|c| q(&c.name)).collect::<Vec<_>>().join(",");
    let head = format!("INSERT INTO {} ({col_list}) VALUES\n", q(&t.name));
    let kinds: Vec<Lit> = cols.iter().map(lit_kind).collect();
    let mut n: u64 = 0;
    let mut stmt = String::new();
    let mut tuple = String::new();
    let mut last = Instant::now();
    {
        let res = src.query_iter(format!("SELECT {col_list} FROM {}", fq(db_name, &t.name))).map_err(db::err)?;
        for row in res {
            let row = row.map_err(db::err)?;
            tuple.clear();
            tuple.push('(');
            for (i, k) in kinds.iter().enumerate() {
                if i > 0 {
                    tuple.push(',');
                }
                tuple.push_str(&sql_value(row.as_ref(i).unwrap_or(&Value::NULL), *k));
            }
            tuple.push(')');
            if !stmt.is_empty() && stmt.len() + tuple.len() > MAX_STMT {
                out.stmt(&stmt)?;
                stmt.clear();
            }
            if stmt.is_empty() {
                stmt.push_str(&head);
            } else {
                stmt.push_str(",\n");
            }
            stmt.push_str(&tuple);
            n += 1;
            if n.is_multiple_of(2000) && last.elapsed().as_millis() > 200 {
                if transfer::CANCEL.load(Ordering::SeqCst) {
                    return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                }
                last = Instant::now();
                progress(Progress {
                    job: job.into(),
                    stage: "data".into(),
                    done: n,
                    total: t.rows_estimate.max(n),
                    message: tr!("{label} — {n} baris", "{label} — {n} rows"),
                });
            }
        }
    }
    if !stmt.is_empty() {
        out.stmt(&stmt)?;
    }
    if !verify {
        return Ok((n, None));
    }
    let m = table_checksum(
        src,
        db_name,
        &t.name,
        &cols.iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
        &cols.iter().map(|c| c.class.clone()).collect::<Vec<_>>(),
    )?;
    Ok((n, Some(m)))
}

/// Jumlah baris + checksum per kolom & per baris dengan ekspresi yang sama seperti verifikasi Transfer.
fn table_checksum(conn: &mut Conn, db_name: &str, table: &str, columns: &[String], classes: &[String]) -> Result<Manifest, String> {
    let cs: Vec<String> = columns.iter().zip(classes).map(|(c, cl)| transfer::cs_expr(&q(c), cl == "bin", cl)).collect();
    let sql = format!("SELECT COUNT(*), {} FROM {}", transfer::checksum_select(&cs), fq(db_name, table));
    let row: Row = conn.query_first(sql).map_err(db::err)?.ok_or_else(|| tr!("Checksum kosong", "Checksum is empty"))?;
    let v = db::row_strings(&row);
    Ok(Manifest {
        table: table.into(),
        rows: v[0].as_deref().and_then(|x| x.parse().ok()).unwrap_or(0),
        columns: columns.to_vec(),
        classes: classes.to_vec(),
        checksums: v[1..].iter().map(|x| x.clone().unwrap_or_default()).collect(),
    })
}

/// Urutkan view agar view yang dirujuk view lain ditulis lebih dulu (SHOW CREATE VIEW selalu menulis `db`.`nama`).
fn order_views(views: Vec<objcopy::Obj>, db_name: &str) -> Vec<objcopy::Obj> {
    let names: Vec<String> = views.iter().map(|v| v.name.clone()).collect();
    let deps: Vec<Vec<usize>> = views
        .iter()
        .enumerate()
        .map(|(i, v)| {
            (0..names.len()).filter(|&j| j != i && v.sql.contains(&format!("{}.{}", q(db_name), q(&names[j])))).collect::<Vec<_>>()
        })
        .collect();
    let mut done = vec![false; views.len()];
    let mut order = Vec::with_capacity(views.len());
    while order.len() < views.len() {
        let ready: Vec<usize> = (0..views.len()).filter(|&i| !done[i] && deps[i].iter().all(|&d| done[d])).collect();
        // Dependensi melingkar: tulis sisanya apa adanya.
        let pick = if ready.is_empty() { (0..views.len()).filter(|&i| !done[i]).collect() } else { ready };
        for i in pick {
            done[i] = true;
            order.push(i);
        }
    }
    let mut slots: Vec<Option<objcopy::Obj>> = views.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| slots[i].take()).collect()
}

fn export_objects(src: &mut Conn, out: &mut Sink, db_name: &str, rep: &mut DumpReport) -> Result<(), String> {
    let mut errs = Vec::new();
    let objs = objcopy::read_objects(src, db_name, &mut errs);
    rep.objects.extend(errs);
    if objs.is_empty() {
        return Ok(());
    }
    let (views, rest): (Vec<_>, Vec<_>) = objs.into_iter().partition(|o| o.kind == "VIEW");
    // Function & procedure dulu (view boleh memanggil function), lalu view, trigger, event.
    let (routines, rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(|o| o.kind == "FUNCTION" || o.kind == "PROCEDURE");
    let ordered = routines.into_iter().chain(order_views(views, db_name)).chain(rest);
    out.w("--\n-- Objek program (DEFINER dilepas: objek dimiliki user yang meng-import; event dibuat DISABLE)\n--\n")?;
    let own_db = format!("{}.", q(db_name));
    for o in ordered {
        // Rujukan ke database asal dibuang agar objek merujuk database tujuan import.
        let mut sql = objcopy::strip_definer(&o.sql).replace(&own_db, "");
        if o.kind == "EVENT" {
            sql = objcopy::disable_event(&sql);
        }
        out.w(&format!("-- {} {}\n", o.kind, q(&o.name)))?;
        if o.kind == "VIEW" {
            out.stmt(&sql)?;
        } else {
            out.w("DELIMITER ;;\n")?;
            out.w("SET @ads_mode = @@SESSION.sql_mode;;\n")?;
            if let Some(m) = &o.sql_mode {
                out.w(&format!("SET SESSION sql_mode = {};;\n", quote_str(m)))?;
            }
            if let Some(tz) = o.time_zone.as_deref().filter(|tz| *tz != "SYSTEM") {
                out.w(&format!("SET time_zone = {};;\n", quote_str(tz)))?;
            }
            out.w(&format!("{sql};;\n"))?;
            out.w("SET SESSION sql_mode = @ads_mode;;\n")?;
            if o.time_zone.as_deref().is_some_and(|tz| tz != "SYSTEM") {
                out.w("SET time_zone = '+00:00';;\n")?;
            }
            out.w("DELIMITER ;\n")?;
            out.statements += 1;
        }
        let msg = if o.kind == "EVENT" {
            tr!(
                "Ditulis (DISABLE — aktifkan setelah import dengan ALTER EVENT … ENABLE).",
                "Written (DISABLED — enable after import with ALTER EVENT … ENABLE)."
            )
        } else {
            tr!("Ditulis.", "Written.")
        };
        rep.objects.push(TableResult {
            table: o.name.clone(),
            status: "ok".into(),
            message: msg,
            verdict: o.kind.into(),
            ddl: sql,
            ..Default::default()
        });
    }
    out.w("\n")?;
    Ok(())
}

// --------------------------------------------------------------------------
// Pembaca statement (streaming, mendukung DELIMITER)
// --------------------------------------------------------------------------

/// Memecah isi file SQL menjadi statement tanpa memuat seluruh file ke memori.
/// Aturan sama dengan `query::split_sql`: string, identifier backtick, komentar, dan `DELIMITER xx`.
/// Baris `-- ADS-DUMP` / `-- ADS-VERIFY` (di luar string/komentar) dikumpulkan sebagai metadata.
pub struct StmtReader<R: BufRead> {
    r: R,
    buf: String,
    line_no: u64,
    delim: Vec<char>,
    cur: String,
    cur_line: u64,
    started: bool,
    quote: Option<char>,
    escape: bool,
    block: bool,
    pending: VecDeque<(u64, String)>,
    eof: bool,
    pub header: Option<serde_json::Value>,
    pub manifest: Vec<Manifest>,
}

impl<R: BufRead> StmtReader<R> {
    pub fn new(r: R) -> Self {
        StmtReader {
            r,
            buf: String::new(),
            line_no: 0,
            delim: vec![';'],
            cur: String::new(),
            cur_line: 0,
            started: false,
            quote: None,
            escape: false,
            block: false,
            pending: VecDeque::new(),
            eof: false,
            header: None,
            manifest: Vec::new(),
        }
    }

    fn flush(&mut self) {
        let s = self.cur.trim();
        if !s.is_empty() && !query::strip_leading_comments(s).trim().is_empty() {
            self.pending.push_back((self.cur_line, s.to_string()));
        }
        self.cur.clear();
        self.started = false;
    }

    fn push(&mut self, c: char) {
        if !self.started && !c.is_whitespace() {
            self.started = true;
            self.cur_line = self.line_no;
        }
        self.cur.push(c);
    }

    fn process_line(&mut self, line: &str) {
        if self.quote.is_none() && !self.block {
            let t = line.trim_start();
            let up: String = t.chars().take(10).collect::<String>().to_uppercase();
            if up.starts_with("DELIMITER ") || up.starts_with("DELIMITER\t") {
                let d: String = t[9..].trim_start().chars().take_while(|c| !c.is_whitespace()).collect();
                if !d.is_empty() {
                    self.flush();
                    self.delim = d.chars().collect();
                    return;
                }
            }
            if let Some(j) = t.strip_prefix(TAG_VERIFY) {
                if let Ok(m) = serde_json::from_str::<Manifest>(j.trim()) {
                    self.manifest.push(m);
                }
                return;
            }
            if let Some(j) = t.strip_prefix(TAG_DUMP) {
                self.header = serde_json::from_str(j.trim()).ok();
                return;
            }
        }
        let chars: Vec<char> = line.chars().collect();
        let n = chars.len();
        let mut i = 0;
        while i < n {
            let c = chars[i];
            if self.block {
                self.push(c);
                i += 1;
                if c == '*' && i < n && chars[i] == '/' {
                    self.push('/');
                    i += 1;
                    self.block = false;
                }
                continue;
            }
            if let Some(qc) = self.quote {
                self.push(c);
                i += 1;
                if self.escape {
                    self.escape = false;
                } else if c == '\\' && qc != '`' {
                    self.escape = true;
                } else if c == qc {
                    if i < n && chars[i] == qc {
                        self.push(qc);
                        i += 1;
                    } else {
                        self.quote = None;
                    }
                }
                continue;
            }
            match c {
                '\'' | '"' | '`' => {
                    self.quote = Some(c);
                    self.push(c);
                    i += 1;
                    continue;
                }
                '-' if i + 1 < n && chars[i + 1] == '-' && (i + 2 >= n || chars[i + 2].is_whitespace()) => {
                    for &ch in &chars[i..] {
                        self.push(ch);
                    }
                    return;
                }
                '#' => {
                    for &ch in &chars[i..] {
                        self.push(ch);
                    }
                    return;
                }
                '/' if i + 1 < n && chars[i + 1] == '*' => {
                    self.push('/');
                    self.push('*');
                    self.block = true;
                    i += 2;
                    continue;
                }
                _ => {}
            }
            let dl = self.delim.len();
            if i + dl <= n && chars[i..i + dl] == self.delim[..] {
                self.flush();
                i += dl;
                continue;
            }
            self.push(c);
            i += 1;
        }
    }
}

impl<R: BufRead> Iterator for StmtReader<R> {
    /// (nomor baris awal, statement)
    type Item = Result<(u64, String), String>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(x) = self.pending.pop_front() {
                return Some(Ok(x));
            }
            if self.eof {
                return None;
            }
            self.buf.clear();
            match self.r.read_line(&mut self.buf) {
                Ok(0) => {
                    self.eof = true;
                    self.flush();
                }
                Ok(_) => {
                    self.line_no += 1;
                    let line = std::mem::take(&mut self.buf);
                    self.process_line(&line);
                    self.buf = line;
                }
                Err(e) => {
                    self.eof = true;
                    let hint = if e.kind() == std::io::ErrorKind::InvalidData {
                        tr!(" File harus berenkode UTF-8.", " The file must be UTF-8 encoded.")
                    } else {
                        String::new()
                    };
                    return Some(Err(tr!(
                        "Gagal membaca file di sekitar baris {}: {e}.{hint}",
                        "Failed to read the file around line {}: {e}.{hint}",
                        self.line_no + 1
                    )));
                }
            }
        }
    }
}

/// Pembaca yang menghitung byte mentah (terkompresi) yang sudah dibaca — untuk progres.
pub(crate) struct Counting<R> {
    pub(crate) inner: R,
    pub(crate) n: Rc<Cell<u64>>,
}
impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let k = self.inner.read(buf)?;
        self.n.set(self.n.get() + k as u64);
        Ok(k)
    }
}

/// Buka file SQL (gzip dideteksi dari isi). Mengembalikan (pembaca, penghitung byte, ukuran file, gzip?).
/// (pembaca statement, penghitung byte, ukuran file, gzip?)
type Opened = (StmtReader<Box<dyn BufRead>>, Rc<Cell<u64>>, u64, bool);

fn open_sql(path: &Path) -> Result<Opened, String> {
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    let mut magic = [0u8; 2];
    let gz = File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && magic == [0x1f, 0x8b];
    let f = File::open(path).map_err(|e| tr!("Gagal membuka file: {e}", "Failed to open the file: {e}"))?;
    let n = Rc::new(Cell::new(0));
    let counted = Counting { inner: f, n: n.clone() };
    let r: Box<dyn BufRead> = if gz {
        Box::new(BufReader::with_capacity(1 << 20, flate2::read::MultiGzDecoder::new(BufReader::new(counted))))
    } else {
        Box::new(BufReader::with_capacity(1 << 20, counted))
    };
    Ok((StmtReader::new(r), n, size, gz))
}

// --------------------------------------------------------------------------
// Klasifikasi statement untuk import
// --------------------------------------------------------------------------

/// Buang komentar di depan dan pembungkus komentar versi `/*!40101 … */`.
pub fn unversion(stmt: &str) -> &str {
    let s = query::strip_leading_comments(stmt);
    match s.strip_prefix("/*!") {
        Some(rest) => {
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            let rest = rest.trim_end();
            rest.strip_suffix("*/").unwrap_or(rest).trim()
        }
        None => s,
    }
}

fn head_words(stmt: &str, n: usize) -> Vec<String> {
    unversion(stmt)
        .split(|c: char| c.is_whitespace() || c == '(' || c == ';')
        .filter(|w| !w.is_empty())
        .take(n)
        .map(|w| w.to_uppercase())
        .collect()
}

/// Statement yang dilewati saat import karena akan mengarahkan data ke / mengubah database lain.
pub fn skip_reason(stmt: &str) -> Option<String> {
    let w = head_words(stmt, 2);
    let a = w.first().map(String::as_str).unwrap_or("");
    let b = w.get(1).map(String::as_str).unwrap_or("");
    match (a, b) {
        ("USE", _) => {
            Some(tr!("USE — semua isi diarahkan ke database tujuan yang dipilih", "USE — all content goes to the selected target database"))
        }
        ("CREATE" | "DROP" | "ALTER", "DATABASE" | "SCHEMA") => Some(tr!(
            "perintah tingkat database — database tujuan dipilih di aplikasi",
            "database-level command — the target database is chosen in the app"
        )),
        _ => None,
    }
}

fn is_data_stmt(stmt: &str) -> bool {
    matches!(head_words(stmt, 1).first().map(String::as_str), Some("INSERT" | "REPLACE" | "UPDATE" | "DELETE" | "LOAD"))
}

fn is_set_stmt(stmt: &str) -> bool {
    head_words(stmt, 1).first().map(String::as_str) == Some("SET")
}

/// Risiko statement (DROP, TRUNCATE, DELETE tanpa WHERE, …) — sama dengan editor SQL.
pub fn risk(stmt: &str) -> Option<String> {
    query::classify(unversion(stmt)).risk
}

/// Nama tabel pada `CREATE TABLE [IF NOT EXISTS] [db.]nama`.
pub fn create_table_name(stmt: &str) -> Option<String> {
    let s = unversion(stmt);
    let up = s.to_uppercase();
    let mut rest = up.strip_prefix("CREATE")?.trim_start();
    for w in ["OR REPLACE", "TEMPORARY"] {
        rest = rest.strip_prefix(w).map(str::trim_start).unwrap_or(rest);
    }
    rest = rest.strip_prefix("TABLE")?.trim_start();
    rest = rest.strip_prefix("IF NOT EXISTS").map(str::trim_start).unwrap_or(rest);
    let off = s.len() - rest.len();
    let orig = &s[off..];
    // Ambil identifier (boleh `db`.`tabel`), lalu bagian terakhir.
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = orig.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '`' => {
                while let Some(d) = chars.next() {
                    if d == '`' {
                        if chars.peek() == Some(&'`') {
                            cur.push('`');
                            chars.next();
                            continue;
                        }
                        break;
                    }
                    cur.push(d);
                }
            }
            '.' => parts.push(std::mem::take(&mut cur)),
            c if c.is_whitespace() || c == '(' => break,
            c => cur.push(c),
        }
    }
    parts.push(cur);
    parts.pop().filter(|p| !p.is_empty())
}

pub(crate) fn snippet(stmt: &str) -> String {
    let s = query::strip_leading_comments(stmt);
    let mut out: String = s.chars().take(300).collect();
    if s.chars().count() > 300 {
        out.push('…');
    }
    out
}

fn mysql_code(e: &mysql::Error) -> u16 {
    match e {
        mysql::Error::MySqlError(m) => m.code,
        _ => 0,
    }
}

// --------------------------------------------------------------------------
// Pratinjau import
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Default)]
pub struct ImportPreview {
    pub path: String,
    pub bytes: u64,
    pub compressed: bool,
    pub statements: u64,
    pub creates: u64,
    pub inserts: u64,
    /// Contoh statement berisiko (maks. 20) dan jumlah totalnya.
    pub destructive: Vec<StmtError>,
    pub destructive_count: u64,
    /// Contoh statement yang akan dilewati (maks. 10) dan jumlah totalnya.
    pub skipped: Vec<StmtError>,
    pub skipped_count: u64,
    /// Header file hasil export aplikasi ini (db asal, server, waktu) — null untuk file lain.
    pub header: Option<serde_json::Value>,
    /// Jumlah tabel yang punya catatan checksum.
    pub verify_tables: u64,
    pub target_exists: bool,
    pub target_tables: u64,
    /// Tabel yang dibuat file tetapi sudah ada di tujuan.
    pub conflicts: Vec<String>,
}

pub fn import_preview(spec: &ImportSpec) -> Result<ImportPreview, String> {
    let path = check_import_path(&spec.path)?;
    if let Ok(c) = store::get(&spec.conn) {
        if c.engine_kind() == crate::driver::Engine::Postgres {
            return crate::dump_pg::import_preview(spec, &c, &path);
        }
    }
    if spec.db.trim().is_empty() {
        return Err(tr!("Isi nama database tujuan.", "Enter the target database name."));
    }
    let (mut rd, _, size, gz) = open_sql(&path)?;
    let mut p = ImportPreview { path: spec.path.clone(), bytes: size, compressed: gz, ..Default::default() };
    let mut created: Vec<String> = Vec::new();
    for item in rd.by_ref() {
        let (line, stmt) = item?;
        p.statements += 1;
        if let Some(why) = skip_reason(&stmt) {
            p.skipped_count += 1;
            if p.skipped.len() < 10 {
                p.skipped.push(StmtError { line, sql: snippet(&stmt), message: why });
            }
            continue;
        }
        if let Some(r) = risk(&stmt) {
            p.destructive_count += 1;
            if p.destructive.len() < 20 {
                p.destructive.push(StmtError { line, sql: snippet(&stmt), message: r });
            }
        }
        if let Some(t) = create_table_name(&stmt) {
            p.creates += 1;
            created.push(t);
        } else if is_data_stmt(&stmt) {
            p.inserts += 1;
        }
    }
    p.header = rd.header.take();
    p.verify_tables = rd.manifest.len() as u64;

    let c = store::get(&spec.conn)?;
    crate::driver::require_mysql_family(&c, "Import SQL Dump")?;
    let mut conn = db::pooled(&c)?;
    p.target_exists = db::databases(&mut conn)?.iter().any(|d| d == &spec.db);
    if p.target_exists {
        let existing: HashSet<String> = db::tables(&mut conn, &spec.db)?.into_iter().map(|t| t.name.to_lowercase()).collect();
        p.target_tables = existing.len() as u64;
        p.conflicts = created.into_iter().filter(|t| existing.contains(&t.to_lowercase())).collect();
    }
    Ok(p)
}

// --------------------------------------------------------------------------
// Import
// --------------------------------------------------------------------------

pub fn import(spec: &ImportSpec, job: &str, progress: &dyn Fn(Progress)) -> Result<DumpReport, String> {
    let path = check_import_path(&spec.path)?;
    if spec.db.trim().is_empty() {
        return Err(tr!("Isi nama database tujuan.", "Enter the target database name."));
    }
    let c = store::get(&spec.conn)?;
    let pg = require_dump_engine(&c, "Import SQL Dump")?;
    let mut rep = new_report("import", &c.name, &spec.db, &path.to_string_lossy());
    let t0 = Instant::now();
    let done = if pg {
        crate::dump_pg::import_inner(spec, &c, &path, job, progress, &mut rep)
    } else {
        import_inner(spec, &c, &path, job, progress, &mut rep)
    };
    if let Err(e) = done {
        rep.issues.push(Issue::new("error", "import", &spec.db, e));
    }
    let mismatched = rep.tables.iter().filter(|t| t.verdict != "TERVERIFIKASI").count();
    rep.verified = !rep.tables.is_empty() && mismatched == 0;
    rep.ok = rep.failed == 0 && mismatched == 0 && !rep.issues.iter().any(|i| i.level == "error");
    rep.summary = tr!(
        "{} statement berhasil, {} gagal, {} dilewati · {} baris dimuat.{}",
        "{} statements succeeded, {} failed, {} skipped · {} rows loaded.{}",
        rep.statements,
        rep.failed,
        rep.skipped,
        rep.rows,
        if rep.tables.is_empty() {
            tr!(
                " File tidak punya catatan checksum (bukan export aplikasi ini) — data tidak diverifikasi.",
                " The file has no checksum records (not exported by this app) — data was not verified."
            )
        } else {
            tr!(
                " Verifikasi: {} dari {} tabel identik dengan sumber.",
                " Verification: {} of {} tables identical to the source.",
                rep.tables.len() - mismatched,
                rep.tables.len()
            )
        }
    );
    finalize(&mut rep, t0);
    Ok(rep)
}

/// Pastikan STRICT_ALL_TABLES aktif (sql_mode lain dari file dipertahankan). Mengembalikan foreign_key_checks.
fn ensure_strict(conn: &mut Conn) -> Result<bool, String> {
    let row: Option<(String, u8)> = conn.query_first("SELECT @@SESSION.sql_mode, @@SESSION.foreign_key_checks").map_err(db::err)?;
    let (mode, fk) = row.unwrap_or_default();
    if !mode.split(',').any(|m| m == "STRICT_ALL_TABLES") {
        let new_mode = if mode.is_empty() { "STRICT_ALL_TABLES".to_string() } else { format!("{mode},STRICT_ALL_TABLES") };
        conn.exec_drop("SET SESSION sql_mode = ?", (new_mode,)).map_err(db::err)?;
    }
    Ok(fk == 1)
}

/// Jalankan satu statement; hasil SELECT (bila ada) dibuang. Mengembalikan jumlah baris terpengaruh.
fn exec(conn: &mut Conn, stmt: &str) -> Result<u64, mysql::Error> {
    let mut res = conn.query_iter(stmt)?;
    let mut affected = 0;
    while let Some(set) = res.iter() {
        affected += set.affected_rows();
        for row in set {
            row?;
        }
    }
    Ok(affected)
}

fn import_inner(
    spec: &ImportSpec,
    c: &store::ConnConfig,
    path: &Path,
    job: &str,
    progress: &dyn Fn(Progress),
    rep: &mut DumpReport,
) -> Result<(), String> {
    let mut conn = db::connect(c, None)?;
    let _running = transfer::Running::new(&[(c, conn.connection_id())]);
    let exists = db::databases(&mut conn)?.iter().any(|d| d == &spec.db);
    if !exists {
        if !spec.create_db {
            return Err(tr!(
                "Database `{}` belum ada. Centang \"buat database bila belum ada\".",
                "Database `{}` does not exist. Tick \"create database if missing\".",
                spec.db
            ));
        }
        conn.query_drop(format!("CREATE DATABASE {} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci", q(&spec.db))).map_err(db::err)?;
    }
    conn.query_drop(format!("USE {}", q(&spec.db))).map_err(db::err)?;
    db::enforce_strict(&mut conn)?;

    let (rd, read_bytes, size, gz) = open_sql(path)?;
    rep.bytes = size;
    rep.compressed = gz;
    let mut rd = rd;
    let mut session_dirty = false;
    let mut fk_warned = false;
    let mut deferred: Vec<(u64, String, String)> = Vec::new();
    let mut last = Instant::now();
    let mut n_stmt: u64 = 0;
    let mut stopped = false;

    let report_progress = |n: u64, rows: u64| {
        progress(Progress {
            job: job.into(),
            stage: "bytes".into(),
            done: read_bytes.get().min(size),
            total: size,
            message: tr!("{n} statement · {rows} baris dimuat", "{n} statements · {rows} rows loaded"),
        })
    };

    for item in rd.by_ref() {
        let (line, stmt) = item?;
        n_stmt += 1;
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err(tr!(
                "Dibatalkan oleh pengguna. Statement yang sudah dijalankan TIDAK dibatalkan (import tidak atomik).",
                "Cancelled by the user. Statements already run were NOT undone (the import is not atomic)."
            ));
        }
        if last.elapsed().as_millis() > 200 {
            last = Instant::now();
            report_progress(n_stmt, rep.rows);
        }
        if let Some(why) = skip_reason(&stmt) {
            rep.skipped += 1;
            if rep.skipped <= 10 {
                rep.issues.push(Issue::new("info", "dilewati", &tr!("baris {line}", "line {line}"), format!("{} — {why}", snippet(&stmt))));
            }
            continue;
        }
        if let Some(r) = risk(&stmt) {
            if !spec.confirm_destructive {
                return Err(tr!(
                    "Statement berisiko di baris {line} belum dikonfirmasi ({r}). Jalankan pratinjau lalu konfirmasi. \
                     Statement sebelumnya sudah dijalankan.",
                    "Risky statement at line {line} is not confirmed ({r}). Run the preview, then confirm. \
                     Earlier statements have already run."
                ));
            }
        }
        let data = is_data_stmt(&stmt);
        if data && session_dirty {
            let fk_on = ensure_strict(&mut conn)?;
            if !fk_on && !fk_warned {
                fk_warned = true;
                rep.issues.push(Issue::new(
                    "warn",
                    "foreign key",
                    &tr!("baris {line}", "line {line}"),
                    tr!("File mematikan foreign_key_checks sebelum memuat data — server tidak memvalidasi relasi untuk baris yang dimuat. \
                     Periksa data anak yatim setelah import.", "The file turns off foreign_key_checks before loading data — the server does not validate relations for the loaded rows. \
                     Check for orphaned child rows after the import."),
                ));
            }
            session_dirty = false;
        }
        match exec(&mut conn, &stmt) {
            Ok(aff) => {
                rep.statements += 1;
                if data {
                    rep.rows += aff;
                }
                if is_set_stmt(&stmt) {
                    session_dirty = true;
                }
            }
            Err(e) => {
                let code = mysql_code(&e);
                let msg = e.to_string();
                let w = head_words(&stmt, 1);
                if is_set_stmt(&stmt) {
                    // Mis. opsi sql_mode lama yang tidak dikenal server baru: lanjutkan dengan peringatan.
                    rep.issues.push(Issue::new("warn", "SET", &tr!("baris {line}", "line {line}"), format!("{} — {msg}", snippet(&stmt))));
                    session_dirty = true;
                    continue;
                }
                // Objek yang bergantung pada objek lain (view → view/function) dicoba lagi di akhir.
                if w.first().map(String::as_str) == Some("CREATE") && matches!(code, 1146 | 1305 | 1356) {
                    deferred.push((line, stmt, msg));
                    continue;
                }
                rep.failed += 1;
                if rep.errors.len() < MAX_ERRORS {
                    rep.errors.push(StmtError { line, sql: snippet(&stmt), message: msg });
                }
                if spec.stop_on_error {
                    stopped = true;
                    break;
                }
            }
        }
    }

    // Ulangi statement yang menunggu dependensi sampai tidak ada kemajuan.
    if !stopped {
        for _ in 0..8 {
            if deferred.is_empty() {
                break;
            }
            let before = deferred.len();
            let mut next = Vec::new();
            for (line, stmt, msg) in deferred {
                match exec(&mut conn, &stmt) {
                    Ok(_) => rep.statements += 1,
                    Err(e) => next.push((line, stmt, if mysql_code(&e) == 0 { msg } else { e.to_string() })),
                }
            }
            deferred = next;
            if deferred.len() == before {
                break;
            }
        }
    }
    for (line, stmt, msg) in deferred {
        rep.failed += 1;
        if rep.errors.len() < MAX_ERRORS {
            rep.errors.push(StmtError {
                line,
                sql: snippet(&stmt),
                message: tr!("{msg} — objek yang dirujuk tidak ada.", "{msg} — the referenced object does not exist."),
            });
        }
    }
    let _ = conn.query_drop("UNLOCK TABLES");
    let _ = conn.query_drop("SET SESSION foreign_key_checks = 1");
    report_progress(n_stmt, rep.rows);
    if stopped {
        rep.issues.push(Issue::new(
            "error",
            "import",
            &spec.db,
            tr!(
                "Import berhenti di error pertama. Statement sebelumnya sudah dijalankan (import tidak atomik) — perbaiki penyebabnya, \
             lalu import ulang ke database kosong.",
                "The import stopped at the first error. Earlier statements have already run (the import is not atomic) — fix the cause, \
             then import again into an empty database."
            ),
        ));
    }

    // Verifikasi dengan catatan checksum dari file export.
    let manifest = std::mem::take(&mut rd.manifest);
    let total = manifest.len() as u64;
    for (i, m) in manifest.iter().enumerate() {
        progress(Progress {
            job: job.into(),
            stage: "verifikasi".into(),
            done: i as u64,
            total,
            message: tr!("Verifikasi [{}/{}] {}", "Verifying [{}/{}] {}", i + 1, total, m.table),
        });
        rep.tables.push(verify_table(&mut conn, &spec.db, m));
    }
    progress(Progress { job: job.into(), stage: "selesai".into(), done: total, total, message: "Selesai".into() });
    Ok(())
}

fn verify_table(conn: &mut Conn, db_name: &str, m: &Manifest) -> TableResult {
    let mut res = TableResult { table: m.table.clone(), rows: m.rows, ..Default::default() };
    match table_checksum(conn, db_name, &m.table, &m.columns, &m.classes) {
        Err(e) => {
            res.status = "gagal".into();
            res.verdict = "GAGAL".into();
            res.message = tr!("Tidak bisa dihitung di tujuan: {e}", "Could not be counted on the target: {e}");
        }
        Ok(t) => {
            let diff: Vec<&str> =
                m.columns.iter().enumerate().filter(|(i, _)| m.checksums.get(*i) != t.checksums.get(*i)).map(|(_, c)| c.as_str()).collect();
            let row_ok = m.checksums.last() == t.checksums.last();
            if t.rows == m.rows && diff.is_empty() && row_ok {
                res.status = "ok".into();
                res.verdict = "TERVERIFIKASI".into();
                res.message = tr!(
                    "{} baris — jumlah & checksum per kolom/baris identik dengan sumber.",
                    "{} rows — counts and per-column/per-row checksums identical to the source.",
                    t.rows
                );
            } else {
                res.status = "gagal".into();
                res.verdict = "TIDAK_COCOK".into();
                res.message = tr!(
                    "File {} baris, tujuan {} baris.{}{}",
                    "File {} rows, target {} rows.{}{}",
                    m.rows,
                    t.rows,
                    if diff.is_empty() { String::new() } else { tr!(" Kolom berbeda: {}.", " Columns that differ: {}.", diff.join(", ")) },
                    if t.rows > m.rows {
                        tr!(
                            " Tabel tujuan mungkin sudah berisi data sebelum import.",
                            " The target table may already have had data before the import."
                        )
                    } else {
                        String::new()
                    }
                );
            }
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_reason_ikut_bahasa() {
        let id = crate::i18n::with_lang("id", || skip_reason("USE `legacy`"));
        let en = crate::i18n::with_lang("en", || skip_reason("USE `legacy`"));
        assert_eq!(id.as_deref(), Some("USE — semua isi diarahkan ke database tujuan yang dipilih"));
        assert_eq!(en.as_deref(), Some("USE — all content goes to the selected target database"));
    }

    fn split(s: &str) -> Vec<String> {
        StmtReader::new(std::io::Cursor::new(s.as_bytes().to_vec())).map(|x| x.unwrap().1).collect()
    }

    #[test]
    fn reader_matches_split_sql() {
        let samples = [
            "SELECT 1; SELECT 2;\nSELECT 'a;b';",
            "INSERT INTO t VALUES ('it\\'s; ok', \"x\"\"y\", `a;b`);\n-- komentar; tidak dipecah\nSELECT 3;",
            "SELECT '\nbaris\nbaru;\n'; /* blok ; komentar\n lanjut */ SELECT 4",
            "DELIMITER ;;\nCREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END;;\nDELIMITER ;\nSELECT 5;",
            "# hash comment ;\nSELECT 6; -- ekor\n",
            "SELECT '\\\\';SELECT 7;",
        ];
        for s in samples {
            assert_eq!(split(s), query::split_sql(s), "sampel: {s:?}");
        }
    }

    #[test]
    fn reader_lines_and_metadata() {
        let s = "-- ADS-DUMP {\"version\":1,\"db\":\"legacy\"}\nSET NAMES utf8mb4;\n\nINSERT INTO a VALUES\n(1),\n(2);\n\
                 -- ADS-VERIFY {\"table\":\"a\",\"rows\":2,\"columns\":[\"id\"],\"classes\":[\"num\"],\"checksums\":[\"1\",\"2\"]}\nSELECT 1;";
        let mut rd = StmtReader::new(std::io::Cursor::new(s.as_bytes().to_vec()));
        let got: Vec<(u64, String)> = rd.by_ref().map(|x| x.unwrap()).collect();
        assert_eq!(got[0], (2, "SET NAMES utf8mb4".into()));
        assert_eq!(got[1].0, 4);
        assert_eq!(got[2], (8, "SELECT 1".into()));
        assert_eq!(rd.header.unwrap()["db"], "legacy");
        assert_eq!(rd.manifest.len(), 1);
        assert_eq!(rd.manifest[0].rows, 2);
    }

    #[test]
    fn literals() {
        assert_eq!(quote_str("a'b\\c\nd\0\r\x1a"), "'a\\'b\\\\c\\nd\\0\\r\\Z'");
        assert_eq!(sql_value(&Value::NULL, Lit::Str), "NULL");
        assert_eq!(sql_value(&Value::Bytes(b"12.50".to_vec()), Lit::Num), "12.50");
        assert_eq!(sql_value(&Value::Bytes(b"1; DROP".to_vec()), Lit::Num), "'1; DROP'");
        assert_eq!(sql_value(&Value::Bytes(vec![0, 255, 16]), Lit::Hex), "0x00FF10");
        assert_eq!(sql_value(&Value::Bytes(vec![]), Lit::Hex), "''");
        assert_eq!(sql_value(&Value::Bytes(vec![0xC3, 0x28]), Lit::Str), "0xC328");
        assert_eq!(sql_value(&Value::Bytes("José".as_bytes().to_vec()), Lit::Str), "'José'");
        // Literal hasil export harus terbaca utuh oleh pemecah statement.
        let stmt = format!("INSERT INTO t VALUES ({});", quote_str("x';\nDROP TABLE t; -- \\"));
        assert_eq!(split(&stmt).len(), 1);
    }

    #[test]
    fn classify_for_import() {
        assert_eq!(unversion("/*!40101 SET NAMES utf8 */"), "SET NAMES utf8");
        assert_eq!(unversion("-- x\n/*!40000 ALTER TABLE `a` DISABLE KEYS */"), "ALTER TABLE `a` DISABLE KEYS");
        assert!(skip_reason("USE `legacy`").is_some());
        assert!(skip_reason("/*!40000 DROP DATABASE IF EXISTS `x`*/").is_some());
        assert!(skip_reason("CREATE DATABASE /*!32312 IF NOT EXISTS*/ `x`").is_some());
        assert!(skip_reason("CREATE TABLE a (id int)").is_none());
        assert!(risk("DROP TABLE IF EXISTS `a`").is_some());
        assert!(risk("TRUNCATE a").is_some());
        assert!(risk("INSERT INTO a VALUES (1)").is_none());
        assert!(is_data_stmt("/*!40000 INSERT INTO a VALUES (1) */"));
        assert!(is_set_stmt("/*!40101 SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE='NO_AUTO_VALUE_ON_ZERO' */"));
        assert_eq!(create_table_name("CREATE TABLE `pel``anggan` (\n id int)").as_deref(), Some("pel`anggan"));
        assert_eq!(create_table_name("create table if not exists db.kota(id int)").as_deref(), Some("kota"));
        assert_eq!(create_table_name("CREATE VIEW v AS SELECT 1"), None);
    }

    #[test]
    fn view_order_follows_dependencies() {
        let mk = |name: &str, sql: &str| objcopy::Obj {
            kind: "VIEW",
            name: name.into(),
            sql: sql.into(),
            sql_mode: None,
            time_zone: None,
            source: String::new(),
            note: String::new(),
        };
        let views = vec![
            mk("a_ringkas", "CREATE VIEW `a_ringkas` AS select count(0) AS `n` from `legacy`.`v_alamat`"),
            mk("v_alamat", "CREATE VIEW `v_alamat` AS select 1 from `legacy`.`alamat`"),
        ];
        let names: Vec<String> = order_views(views, "legacy").into_iter().map(|v| v.name).collect();
        assert_eq!(names, vec!["v_alamat", "a_ringkas"]);
    }

    #[test]
    fn export_path_rules() {
        assert!(check_export_path("", false).is_err());
        assert!(check_export_path("relatif.sql", false).is_err());
        let dir = std::env::temp_dir();
        assert!(check_export_path(&dir.join("x.txt").to_string_lossy(), false).is_err());
        assert!(check_export_path(&dir.join("ads_tidak_ada_folder/x.sql").to_string_lossy(), false).is_err());
        let f = dir.join(format!("ads_test_{}.sql", std::process::id()));
        fs::write(&f, "x").unwrap();
        assert!(check_export_path(&f.to_string_lossy(), false).unwrap_err().starts_with("FILE_EXISTS"));
        assert!(check_export_path(&f.to_string_lossy(), true).is_ok());
        let _ = fs::remove_file(&f);
        assert!(check_export_path(&dir.join("db.sql.gz").to_string_lossy(), false).is_ok());
    }
}
