//! Clone seluruh tabel sebuah database dari server lama ke server baru (alur upgrade versi).
//!
//! Per tabel: SHOW CREATE TABLE -> penyesuaian DDL untuk versi baru -> CREATE di tujuan
//! -> transfer data identitas (semua kolom) dengan verifikasi checksum.
//! Foreign key dilepas dari DDL dan dipasang ulang SETELAH semua data masuk, sehingga
//! urutan tabel tidak masalah dan server memvalidasi integritas referensial seluruh data.

use crate::db::{self, fq, q};
use crate::store;
use crate::transfer::{self, Issue, Mapping, Progress, Report, TransferSpec};
use mysql::prelude::*;
use mysql::Conn;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use std::time::Instant;

#[derive(Debug, Clone, Deserialize)]
pub struct CloneSpec {
    pub src_conn: String,
    pub src_db: String,
    pub tgt_conn: String,
    pub tgt_db: String,
    /// Kosong = semua tabel.
    #[serde(default)]
    pub tables: Vec<String>,
    #[serde(default)]
    pub convert_innodb: bool,
    #[serde(default)]
    pub fix_zero_dates: bool,
    #[serde(default)]
    pub row_format_dynamic: bool,
    /// Ubah charset tabel/kolom ke utf8mb4.
    #[serde(default)]
    pub to_utf8mb4: bool,
    /// "skip" | "drop" — perlakuan bila tabel sudah ada di tujuan.
    #[serde(default)]
    pub existing: String,
    #[serde(default)]
    pub confirm_drop: bool,
    /// Salin juga view, function, procedure, trigger, dan event (setelah data & FK selesai).
    #[serde(default)]
    pub copy_objects: bool,
    /// PostgreSQL: pindahkan owner objek ke role yang sama dengan sumber (role harus ada di tujuan).
    #[serde(default)]
    pub copy_owner: bool,
    /// PostgreSQL: salin semua large object database sumber dengan OID yang sama.
    #[serde(default)]
    pub copy_large_objects: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct TableResult {
    pub table: String,
    pub status: String,
    pub message: String,
    pub rows: u64,
    pub verdict: String,
    pub ddl: String,
    /// Asal objek (`db`.`nama`) bila nama tujuan berbeda — dipakai fitur Gabung.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CloneReport {
    pub id: String,
    pub kind: String,
    pub started: String,
    pub finished: String,
    pub duration_ms: u128,
    pub source: String,
    pub target: String,
    pub tables: Vec<TableResult>,
    pub foreign_keys: Vec<TableResult>,
    /// Objek program (view/routine/trigger/event); `verdict` berisi jenis objek.
    pub objects: Vec<TableResult>,
    pub issues: Vec<Issue>,
    pub summary: String,
    pub ok: bool,
    pub report_path: Option<String>,
}

/// Penyesuaian DDL dari SHOW CREATE TABLE. Mengembalikan (DDL tanpa FK, daftar klausa FK).
pub fn adapt_ddl(ddl: &str, spec: &CloneSpec) -> (String, Vec<String>) {
    let mut fks = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for line in ddl.lines() {
        let t = line.trim();
        if t.starts_with("CONSTRAINT ") && t.contains("FOREIGN KEY") {
            fks.push(t.trim_end_matches(',').to_string());
            continue;
        }
        lines.push(line.to_string());
    }
    // Hapus koma menggantung sebelum baris penutup ")".
    if let Some(close) = lines.iter().rposition(|l| l.starts_with(')')) {
        if close > 0 {
            let prev = lines[close - 1].trim_end().trim_end_matches(',').to_string();
            lines[close - 1] = prev;
        }
    }
    let mut out = lines.join("\n");

    if spec.fix_zero_dates {
        for (from, to) in [
            ("NOT NULL DEFAULT '0000-00-00 00:00:00'", "NULL DEFAULT NULL"),
            ("NOT NULL DEFAULT '0000-00-00'", "NULL DEFAULT NULL"),
            ("DEFAULT '0000-00-00 00:00:00'", "DEFAULT NULL"),
            ("DEFAULT '0000-00-00'", "DEFAULT NULL"),
        ] {
            out = out.replace(from, to);
        }
        // Kolom tanggal NOT NULL tanpa default juga bisa berisi zero date -> jadikan NULL-able.
        out = out
            .lines()
            .map(|l| {
                let t = l.trim_start();
                let is_date = t.starts_with('`')
                    && [" date ", " datetime", " timestamp"].iter().any(|k| t.contains(k))
                    && !t.contains("CURRENT_TIMESTAMP");
                if is_date && t.contains(" NOT NULL") {
                    l.replacen(" NOT NULL", " NULL", 1)
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    let (body, opts) = match out.rfind("\n)") {
        Some(i) => (out[..i + 2].to_string(), out[i + 2..].to_string()),
        None => (out.clone(), String::new()),
    };
    let mut opts = opts;
    if spec.convert_innodb {
        for e in ["MyISAM", "Aria", "MEMORY", "ARCHIVE"] {
            opts = opts.replace(&format!("ENGINE={e}"), "ENGINE=InnoDB");
            // Partisi ditulis "ENGINE = MyISAM": semua partisi harus ber-engine sama dengan tabel.
            opts = opts.replace(&format!("ENGINE = {e}"), "ENGINE = InnoDB");
        }
    }
    if spec.row_format_dynamic {
        for f in ["COMPACT", "REDUNDANT", "FIXED", "PAGE"] {
            opts = opts.replace(&format!("ROW_FORMAT={f}"), "ROW_FORMAT=DYNAMIC");
        }
        if opts.contains("ENGINE=InnoDB") && !opts.contains("ROW_FORMAT=") {
            opts.push_str(" ROW_FORMAT=DYNAMIC");
        }
    }
    let mut body = body;
    if spec.to_utf8mb4 {
        for cs in ["latin1", "utf8mb3", "utf8"] {
            opts = opts.replace(&format!("CHARSET={cs} "), "CHARSET=utf8mb4 ");
            if opts.ends_with(&format!("CHARSET={cs}")) {
                let n = opts.len() - cs.len();
                opts.replace_range(n.., "utf8mb4");
            }
            body = body.replace(&format!("CHARACTER SET {cs} "), "CHARACTER SET utf8mb4 ");
        }
        opts = opts.split_whitespace().filter(|w| !w.starts_with("COLLATE=")).collect::<Vec<_>>().join(" ");
        body = body
            .lines()
            .map(|l| match l.find(" COLLATE ") {
                Some(i) => {
                    let rest = &l[i + 9..];
                    let end = rest.find(' ').map(|e| i + 9 + e).unwrap_or(l.len());
                    format!("{}{}", &l[..i], &l[end..])
                }
                None => l.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        if !opts.starts_with(' ') {
            opts.insert(0, ' ');
        }
    }
    (format!("{body}{opts}"), fks)
}

/// Perbaikan error 1075 (MyISAM -> InnoDB): kolom AUTO_INCREMENT yang bukan kolom pertama
/// sebuah index ditolak InnoDB. Tambahkan `KEY idx_auto_<kolom> (<kolom>)`.
pub fn add_auto_inc_key(ddl: &str) -> Option<String> {
    let col_line = ddl.lines().map(str::trim).find(|l| l.starts_with('`') && l.contains("AUTO_INCREMENT"))?;
    let end = col_line[1..].find('`')? + 1;
    let col = &col_line[1..end];
    let close = ddl.rfind("\n)")?;
    let key = format!(",\n  KEY {} ({})", q(&format!("idx_auto_{col}")), q(col));
    Some(format!("{}{}{}", &ddl[..close], key, &ddl[close..]))
}

pub fn run(spec: &CloneSpec, job: &str, progress: &dyn Fn(Progress)) -> CloneReport {
    let mut rep = new_report("clone", &spec.src_db, &spec.tgt_db);
    let t0 = Instant::now();
    if let Err(e) = run_inner(spec, job, progress, &mut rep) {
        rep.issues.push(Issue::new("error", "clone", &spec.tgt_db, e));
    }
    finalize(&mut rep, t0);
    rep
}

pub(crate) fn new_report(kind: &str, source: &str, target: &str) -> CloneReport {
    let now = chrono::Local::now();
    CloneReport {
        id: format!("{}_{}", now.format("%Y%m%d_%H%M%S"), target),
        kind: kind.into(),
        started: now.format("%Y-%m-%d %H:%M:%S").to_string(),
        source: source.into(),
        target: target.into(),
        ..Default::default()
    }
}

/// Hitung status & ringkasan, lalu simpan laporan (dipakai Clone dan Gabung).
pub(crate) fn finalize(rep: &mut CloneReport, t0: Instant) {
    let failed = rep.tables.iter().filter(|t| t.status == "gagal").count()
        + rep.foreign_keys.iter().filter(|t| t.status == "gagal").count()
        + rep.objects.iter().filter(|t| t.status == "gagal").count();
    let unverified = rep.tables.iter().filter(|t| t.status == "ok" && t.verdict != "TERVERIFIKASI").count();
    rep.ok = failed == 0 && !rep.issues.iter().any(|i| i.level == "error");
    rep.summary = tr!(
        "{} tabel diproses: {} terverifikasi identik, {} perlu ditinjau, {} gagal, {} dilewati. Foreign key: {} terpasang, {} gagal.{}",
        "{} tables processed: {} verified identical, {} need review, {} failed, {} skipped. Foreign keys: {} added, {} failed.{}",
        rep.tables.len(),
        rep.tables.iter().filter(|t| t.verdict == "TERVERIFIKASI").count(),
        unverified,
        rep.tables.iter().filter(|t| t.status == "gagal").count(),
        rep.tables.iter().filter(|t| t.status == "dilewati").count(),
        rep.foreign_keys.iter().filter(|t| t.status == "ok").count(),
        rep.foreign_keys.iter().filter(|t| t.status == "gagal").count(),
        if rep.objects.is_empty() {
            String::new()
        } else {
            tr!(
                " Objek program: {} dibuat, {} gagal, {} dilewati.",
                " Program objects: {} created, {} failed, {} skipped.",
                rep.objects.iter().filter(|t| t.status == "ok" || t.status == "peringatan").count(),
                rep.objects.iter().filter(|t| t.status == "gagal").count(),
                rep.objects.iter().filter(|t| t.status == "dilewati").count(),
            )
        },
    );
    rep.duration_ms = t0.elapsed().as_millis();
    rep.finished = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    rep.report_path = store::save_report(&rep.kind.clone(), &rep.id, rep);
}

/// DROP tabel tujuan (foreign_key_checks dimatikan hanya selama DROP).
pub(crate) fn drop_target_table(tgt: &mut Conn, tgt_db: &str, table: &str) -> Result<(), String> {
    let _ = tgt.query_drop("SET SESSION foreign_key_checks = 0");
    let r = tgt.query_drop(format!("DROP TABLE {}", fq(tgt_db, table)));
    let _ = tgt.query_drop("SET SESSION foreign_key_checks = 1");
    r.map_err(|e| tr!("Gagal DROP tabel lama: {e}", "Failed to DROP the old table: {e}"))
}

/// Tabel sumber → tabel tujuan untuk `create_and_copy`.
pub(crate) struct TableCopy<'a> {
    pub src_conn: &'a str,
    pub src_db: &'a str,
    pub src_table: &'a str,
    pub tgt_conn: &'a str,
    pub tgt_db: &'a str,
    pub tgt_table: &'a str,
    pub fix_zero_dates: bool,
}

/// CREATE tabel tujuan dari DDL yang sudah disesuaikan (dengan perbaikan error 1075), lalu salin
/// data identitas (semua kolom non-generated) dalam satu transaksi + verifikasi checksum.
/// Hasil ditulis ke `res`. Mengembalikan `true` bila tabel berhasil dibuat (FK boleh dipasang).
pub(crate) fn create_and_copy(
    tgt: &mut Conn,
    c: &TableCopy,
    ddl: String,
    res: &mut TableResult,
    job: &str,
    label: &str,
    progress: &dyn Fn(Progress),
) -> Result<bool, String> {
    let mut new_ddl = ddl;
    let mut created = tgt.query_drop(&new_ddl);
    if let Err(e) = &created {
        if e.to_string().contains("1075") {
            if let Some(fixed) = add_auto_inc_key(&new_ddl) {
                created = tgt.query_drop(&fixed);
                if created.is_ok() {
                    res.message.push_str(&tr!(
                        "Ditambahkan index idx_auto_* untuk kolom AUTO_INCREMENT (syarat InnoDB). ",
                        "Added index idx_auto_* for the AUTO_INCREMENT column (required by InnoDB). "
                    ));
                    new_ddl = fixed;
                }
            }
        }
    }
    res.ddl = new_ddl;
    if let Err(e) = created {
        res.status = "gagal".into();
        res.message.push_str(&format!("CREATE TABLE gagal: {e}"));
        return Ok(false);
    }

    // Transfer identitas: semua kolom non-generated dengan nama sama.
    let tcols = db::columns(tgt, c.tgt_db, c.tgt_table)?;
    let mappings: Vec<Mapping> = tcols
        .iter()
        .filter(|col| !col.is_generated())
        .map(|col| Mapping {
            target: col.name.clone(),
            mode: "column".into(),
            sources: vec![col.name.clone()],
            separator: String::new(),
            constant: String::new(),
            transforms: if c.fix_zero_dates && col.class == "date" && col.nullable { vec!["zero_date_null".into()] } else { vec![] },
            ..Default::default()
        })
        .collect();
    let tspec = TransferSpec {
        src_conn: c.src_conn.into(),
        src_db: c.src_db.into(),
        src_table: c.src_table.into(),
        joins: vec![],
        tgt_conn: c.tgt_conn.into(),
        tgt_db: c.tgt_db.into(),
        tgt_table: c.tgt_table.into(),
        where_clause: String::new(),
        write_mode: "INSERT".into(),
        truncate_first: false,
        confirm_overwrite: false,
        confirm_skip: false,
        atomic: true,
        batch_size: 500,
        limit: 0,
        mappings,
    };
    let sub = |p: Progress| {
        progress(Progress {
            job: job.into(),
            stage: format!("data:{}", p.stage),
            done: p.done,
            total: p.total,
            message: format!("{label} — {}", p.message),
        })
    };
    let r: Report = transfer::execute(&tspec, job, &sub);
    res.rows = r.rows_written;
    res.verdict = r.verdict.clone();
    if let Some(e) = &r.error {
        res.status = "gagal".into();
        res.message.push_str(e);
        // Tampilkan temuan validasi yang memblokir.
        let errs: Vec<String> = r.issues.iter().filter(|x| x.level == "error").map(|x| format!("{}: {}", x.object, x.message)).collect();
        if !errs.is_empty() {
            res.message.push_str(&format!("\n{}", errs.join("\n")));
        }
    } else {
        res.message.push_str(&r.verdict_detail);
    }
    Ok(true)
}

pub(crate) fn emit_table_done(
    progress: &dyn Fn(Progress),
    job: &str,
    done: u64,
    total: u64,
    label: &str,
    res: &TableResult,
    elapsed_ms: u128,
) {
    let icon = match res.status.as_str() {
        "ok" => "✓",
        "dilewati" => "↷",
        _ => "✗",
    };
    let secs = format!("{:.1} dtk", elapsed_ms as f64 / 1000.0);
    let msg = match res.status.as_str() {
        "ok" => {
            let v = if res.verdict.is_empty() { "OK" } else { res.verdict.as_str() };
            tr!("{icon} {label} — {} baris · {v} ({secs})", "{icon} {label} — {} rows · {v} ({secs})", res.rows)
        }
        "dilewati" => tr!("{icon} {label} — dilewati ({secs})", "{icon} {label} — skipped ({secs})"),
        _ => tr!("{icon} {label} — GAGAL ({secs})", "{icon} {label} — FAILED ({secs})"),
    };
    progress(Progress { job: job.into(), stage: "tabel_done".into(), done, total, message: msg });
}

fn run_inner(spec: &CloneSpec, job: &str, progress: &dyn Fn(Progress), rep: &mut CloneReport) -> Result<(), String> {
    if spec.existing == "drop" && !spec.confirm_drop {
        return Err(tr!(
            "Opsi DROP tabel yang sudah ada butuh konfirmasi eksplisit.",
            "The option to DROP existing tables needs explicit confirmation."
        ));
    }
    let sc = store::get(&spec.src_conn)?;
    let tc = store::get(&spec.tgt_conn)?;
    if sc.engine_kind() == crate::driver::Engine::Postgres || tc.engine_kind() == crate::driver::Engine::Postgres {
        if sc.engine_kind() != tc.engine_kind() {
            return Err(tr!(
                "Clone PostgreSQL hanya bisa antar server PostgreSQL. Untuk lintas engine gunakan Transfer.",
                "PostgreSQL clone only works between PostgreSQL servers. Use Transfer for cross-engine moves."
            ));
        }
        return crate::clone_pg::run_inner(spec, &sc, &tc, job, progress, rep);
    }
    crate::driver::require_mysql_family(&sc, "Clone Database")?;
    crate::driver::require_mysql_family(&tc, "Clone Database")?;
    let mut src = db::connect(&sc, Some(&spec.src_db))?;
    let mut tgt = db::connect(&tc, None)?;
    db::tune_long_session(&mut src);
    db::tune_long_session(&mut tgt);
    // Dua profil berbeda bisa menuju server yang sama: tanpa cek ini opsi DROP menghapus tabel sumber.
    if db::same_database(&mut src, &spec.src_db, &mut tgt, &spec.tgt_db)? {
        return Err(tr!(
            "Sumber dan tujuan adalah database yang sama ({}) di server yang sama — pakai nama database atau server lain.",
            "Source and target are the same database ({}) on the same server — use another database name or server.",
            spec.src_db
        ));
    }

    tgt.query_drop(format!("CREATE DATABASE IF NOT EXISTS {} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci", q(&spec.tgt_db)))
        .map_err(db::err)?;
    tgt.query_drop(format!("USE {}", q(&spec.tgt_db))).map_err(db::err)?;

    let all = db::tables(&mut src, &spec.src_db)?;
    let list: Vec<String> = all
        .iter()
        .filter(|t| t.table_type == "BASE TABLE")
        .map(|t| t.name.clone())
        .filter(|n| spec.tables.is_empty() || spec.tables.contains(n))
        .collect();
    let existing: Vec<String> = db::tables(&mut tgt, &spec.tgt_db)?.into_iter().map(|t| t.name).collect();
    let total = list.len() as u64;
    let mut pending_fks: Vec<(String, String)> = Vec::new();

    for (i, table) in list.iter().enumerate() {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
        }
        db::ensure_alive(&mut src, &sc, Some(&spec.src_db))?;
        db::ensure_alive(&mut tgt, &tc, Some(&spec.tgt_db))?;
        let t0 = Instant::now();
        let label = format!("[{}/{}] {}", i + 1, total, table);
        progress(Progress { job: job.into(), stage: "tabel".into(), done: i as u64, total, message: label.clone() });
        let mut res = TableResult { table: table.clone(), status: "ok".into(), ..Default::default() };

        if existing.contains(table) {
            if spec.existing == "drop" {
                if let Err(e) = drop_target_table(&mut tgt, &spec.tgt_db, table) {
                    res.status = "gagal".into();
                    res.message = e;
                    emit_table_done(progress, job, (i + 1) as u64, total, &label, &res, t0.elapsed().as_millis());
                    rep.tables.push(res);
                    continue;
                }
            } else {
                res.status = "dilewati".into();
                res.message = tr!("Tabel sudah ada di tujuan.", "The table already exists on the target.");
                emit_table_done(progress, job, (i + 1) as u64, total, &label, &res, t0.elapsed().as_millis());
                rep.tables.push(res);
                continue;
            }
        }

        let ddl: Option<(String, String)> = src.query_first(format!("SHOW CREATE TABLE {}", fq(&spec.src_db, table))).map_err(db::err)?;
        let Some((_, ddl)) = ddl else { continue };
        let (new_ddl, fks) = adapt_ddl(&ddl, spec);
        let c = TableCopy {
            src_conn: &spec.src_conn,
            src_db: &spec.src_db,
            src_table: table,
            tgt_conn: &spec.tgt_conn,
            tgt_db: &spec.tgt_db,
            tgt_table: table,
            fix_zero_dates: spec.fix_zero_dates,
        };
        if create_and_copy(&mut tgt, &c, new_ddl, &mut res, job, &label, progress)? {
            for fk in fks {
                pending_fks.push((table.clone(), fk));
            }
        }
        emit_table_done(progress, job, (i + 1) as u64, total, &label, &res, t0.elapsed().as_millis());
        rep.tables.push(res);
    }

    db::ensure_alive(&mut src, &sc, Some(&spec.src_db))?;
    db::ensure_alive(&mut tgt, &tc, Some(&spec.tgt_db))?;

    // Pasang foreign key setelah semua data masuk: server memvalidasi semua baris.
    let n = pending_fks.len() as u64;
    for (k, (table, fk)) in pending_fks.iter().enumerate() {
        progress(Progress { job: job.into(), stage: "fk".into(), done: k as u64, total: n, message: format!("Foreign key {table}: {fk}") });
        let sql = format!("ALTER TABLE {} ADD {fk}", fq(&spec.tgt_db, table));
        let (status, message) = match tgt.query_drop(&sql) {
            Ok(_) => {
                ("ok", tr!("Terpasang & seluruh data lolos validasi referensial.", "Added, and all data passed referential validation."))
            }
            Err(e) => (
                "gagal",
                tr!(
                    "{e}. Kemungkinan ada baris anak yatim (data lama MyISAM tanpa FK) — periksa sebelum dipasang.",
                    "{e}. There may be orphaned child rows (old MyISAM data without FKs) — check before adding it."
                ),
            ),
        };
        rep.foreign_keys.push(TableResult { table: table.clone(), status: status.into(), message, ddl: sql, ..Default::default() });
    }
    // Objek program terakhir: trigger tidak boleh menyala saat data dimuat, view butuh tabelnya.
    if spec.copy_objects {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
        }
        let emit =
            |m: String| progress(Progress { job: job.into(), stage: "objek".into(), done: 0, total: 0, message: format!("Objek: {m}") });
        rep.objects = crate::objcopy::copy_all(&mut src, &mut tgt, &spec.src_db, &spec.tgt_db, None, &emit);
    }
    progress(Progress { job: job.into(), stage: "selesai".into(), done: total, total, message: "Selesai".into() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> CloneSpec {
        CloneSpec {
            copy_owner: false,
            copy_large_objects: false,
            src_conn: String::new(),
            src_db: String::new(),
            tgt_conn: String::new(),
            tgt_db: String::new(),
            tables: vec![],
            convert_innodb: true,
            fix_zero_dates: true,
            row_format_dynamic: true,
            to_utf8mb4: false,
            existing: "skip".into(),
            confirm_drop: false,
            copy_objects: false,
        }
    }

    #[test]
    fn strips_fk_and_fixes_ddl() {
        let ddl = "CREATE TABLE `a` (\n  `id` int(11) NOT NULL AUTO_INCREMENT,\n  `tgl` date NOT NULL DEFAULT '0000-00-00',\n  `ts` datetime NOT NULL,\n  `b_id` int(11) DEFAULT NULL,\n  PRIMARY KEY (`id`),\n  KEY `b_id` (`b_id`),\n  CONSTRAINT `fk_b` FOREIGN KEY (`b_id`) REFERENCES `b` (`id`)\n) ENGINE=MyISAM DEFAULT CHARSET=latin1";
        let (out, fks) = adapt_ddl(ddl, &spec());
        assert_eq!(fks, vec!["CONSTRAINT `fk_b` FOREIGN KEY (`b_id`) REFERENCES `b` (`id`)"]);
        assert!(out.contains("KEY `b_id` (`b_id`)\n)"));
        assert!(out.contains("`tgl` date NULL DEFAULT NULL"));
        assert!(out.contains("`ts` datetime NULL"));
        assert!(out.contains("ENGINE=InnoDB"));
        assert!(out.contains("ROW_FORMAT=DYNAMIC"));
        assert!(!out.contains("FOREIGN KEY"));
    }

    #[test]
    fn partitions_follow_engine_conversion() {
        let ddl = "CREATE TABLE `p` (\n  `id` int(11) NOT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=MyISAM DEFAULT CHARSET=latin1\n/*!50100 PARTITION BY RANGE (id)\n(PARTITION p0 VALUES LESS THAN (10) ENGINE = MyISAM,\n PARTITION p1 VALUES LESS THAN MAXVALUE ENGINE = MyISAM) */";
        let (out, _) = adapt_ddl(ddl, &spec());
        assert!(!out.contains("MyISAM"), "{out}");
        assert!(out.contains("ENGINE = InnoDB"), "{out}");
    }

    #[test]
    fn auto_inc_key_fix() {
        let ddl = "CREATE TABLE `pbjk` (\n  `kode` varchar(5) NOT NULL,\n  `no` int(11) NOT NULL AUTO_INCREMENT,\n  PRIMARY KEY (`kode`,`no`)\n) ENGINE=InnoDB";
        let out = add_auto_inc_key(ddl).unwrap();
        assert!(out.contains("PRIMARY KEY (`kode`,`no`),\n  KEY `idx_auto_no` (`no`)\n) ENGINE=InnoDB"), "{out}");
    }

    #[test]
    fn utf8mb4_conversion() {
        let mut s = spec();
        s.to_utf8mb4 = true;
        let ddl = "CREATE TABLE `a` (\n  `n` varchar(10) CHARACTER SET latin1 COLLATE latin1_bin NOT NULL\n) ENGINE=InnoDB DEFAULT CHARSET=latin1 COLLATE=latin1_swedish_ci";
        let (out, _) = adapt_ddl(ddl, &s);
        assert!(out.contains("`n` varchar(10) CHARACTER SET utf8mb4 NOT NULL"), "{out}");
        assert!(out.contains("DEFAULT CHARSET=utf8mb4"), "{out}");
        assert!(!out.contains("COLLATE"), "{out}");
    }
}
