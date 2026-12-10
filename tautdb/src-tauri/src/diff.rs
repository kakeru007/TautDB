//! Structure Sync (Schema Diff): membandingkan struktur tabel antar dua database/server
//! dan menghasilkan DDL sinkronisasi yang aman dengan konfirmasi eksplisit untuk operasi destruktif.

use crate::db::{self, fq};
use crate::driver::Engine;
use crate::{designer, designer_pg, store, transfer};
use mysql::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::time::Instant;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct DiffReq {
    pub src_conn: String,
    pub src_db: String,
    pub tgt_conn: String,
    pub tgt_db: String,
    #[serde(default)]
    pub include_drops: bool,
    #[serde(default = "default_true")]
    pub ignore_collation: bool,
    #[serde(default)]
    pub ignore_engine: bool,
    #[serde(default)]
    pub tables: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TableDiff {
    pub table: String,
    /// "SAME" | "ONLY_SRC" | "ONLY_TGT" | "DIFF"
    pub status: String,
    pub changes: Vec<String>,
    pub statements: Vec<String>,
    pub warnings: Vec<designer::Warning>,
    pub destructive: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffReport {
    pub src_db: String,
    pub tgt_db: String,
    pub duration_ms: u64,
    pub same: usize,
    pub only_src: usize,
    pub only_tgt: usize,
    pub modified: usize,
    pub tables: Vec<TableDiff>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct SyncReq {
    pub tgt_conn: String,
    pub tgt_db: String,
    pub statements: Vec<String>,
    #[serde(default)]
    pub confirm_destructive: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncResult {
    pub ok: bool,
    pub executed: Vec<String>,
    pub error: Option<String>,
    pub failed_statement: Option<String>,
    pub duration_ms: u64,
}

pub fn is_destructive_sql(sql: &str) -> bool {
    let up = sql.to_uppercase();
    // PostgreSQL: DROP CONSTRAINT/IDENTITY, ALTER COLUMN ... TYPE (konversi data, bisa gagal/memotong).
    let pg_type_change = up.contains("ALTER COLUMN") && (up.contains(" TYPE ") || up.contains("SET DATA TYPE"));
    pg_type_change
        || [
            "DROP TABLE",
            "DROP COLUMN",
            "DROP PRIMARY KEY",
            "DROP INDEX",
            "DROP FOREIGN KEY",
            "DROP CONSTRAINT",
            "DROP IDENTITY",
            "CHANGE COLUMN",
            "MODIFY COLUMN",
            "TRUNCATE",
        ]
        .iter()
        .any(|kw| up.contains(kw))
}

/// Default `nextval('schema.seq'::regclass)` (kolom serial): memuat nama schema sumber, jadi tidak boleh disalin ke schema lain.
pub(crate) fn is_serial_default(c: &designer::ColumnDef) -> bool {
    c.default_kind == "expr" && c.default_value.to_lowercase().contains("nextval(")
}

/// Kolom serial → identity (sama seperti Clone PostgreSQL), karena sequence serial milik schema asal.
pub(crate) fn serial_to_identity(c: &mut designer::ColumnDef) -> bool {
    if is_serial_default(c) && !c.auto_increment {
        c.auto_increment = true;
        c.default_kind = "none".into();
        c.default_value.clear();
        return true;
    }
    false
}

fn col_type_label(c: &designer::ColumnDef) -> String {
    let base = c.data_type.to_lowercase();
    if c.length.trim().is_empty() {
        base
    } else {
        format!("{base}({})", c.length.trim())
    }
}

fn clear_design_originals(d: &mut designer::TableDesign, ignore_collation: bool, ignore_engine: bool) {
    d.original = None;
    if ignore_collation {
        d.collation.clear();
    }
    if ignore_engine {
        d.engine.clear();
    }
    for c in &mut d.columns {
        c.original = None;
        if ignore_collation {
            c.collation.clear();
        }
    }
    for i in &mut d.indexes {
        i.original = None;
    }
    for f in &mut d.fks {
        f.original = None;
    }
}

fn index_matches(a: &designer::IndexDef, b: &designer::IndexDef) -> bool {
    if a.kind == "PRIMARY" && b.kind == "PRIMARY" {
        return true;
    }
    a.kind != "PRIMARY" && b.kind != "PRIMARY" && a.name.eq_ignore_ascii_case(&b.name)
}

fn index_same(a: &designer::IndexDef, b: &designer::IndexDef) -> bool {
    a.kind == b.kind
        && a.name.eq_ignore_ascii_case(&b.name)
        && a.columns.len() == b.columns.len()
        && a.columns.iter().zip(&b.columns).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

pub fn diff_table_designs(
    tgt_db: &str,
    src: &designer::TableDesign,
    tgt: &designer::TableDesign,
    include_drops: bool,
    ignore_collation: bool,
    ignore_engine: bool,
) -> Result<TableDiff, String> {
    diff_designs(Engine::MariaDb, tgt_db, src, tgt, include_drops, ignore_collation, ignore_engine)
}

/// Inti pembanding: bekerja pada `TableDesign` (netral engine); rendering & rencana ALTER memakai designer engine terkait.
pub(crate) fn diff_designs(
    eng: Engine,
    tgt_db: &str,
    src: &designer::TableDesign,
    tgt: &designer::TableDesign,
    include_drops: bool,
    ignore_collation: bool,
    ignore_engine: bool,
) -> Result<TableDiff, String> {
    let pgx = eng == Engine::Postgres;
    let mut changes: Vec<String> = Vec::new();
    let mut extra_warnings: Vec<designer::Warning> = Vec::new();

    let desired_engine = if ignore_engine || src.engine.is_empty() { tgt.engine.clone() } else { src.engine.clone() };
    let desired_collation = if ignore_collation || src.collation.is_empty() { tgt.collation.clone() } else { src.collation.clone() };

    if !desired_engine.is_empty() && !desired_engine.eq_ignore_ascii_case(&tgt.engine) {
        changes.push(format!("~ Engine {} → {desired_engine}", tgt.engine));
    }
    if !desired_collation.is_empty() && desired_collation != tgt.collation {
        changes.push(format!("~ Collation {} → {desired_collation}", tgt.collation));
    }
    if src.comment != tgt.comment {
        changes.push("~ Komentar tabel diubah".into());
    }

    // ---- Kolom (pertahankan urutan kolom target yang dipertahankan agar tidak memicu AFTER/FIRST move)
    let mut desired_cols: Vec<designer::ColumnDef> = Vec::new();
    for oc in &tgt.columns {
        if let Some(sc) = src.columns.iter().find(|c| c.name.eq_ignore_ascii_case(&oc.name)) {
            if !oc.generated.is_empty() || !sc.generated.is_empty() {
                let mut keep = oc.clone();
                keep.original = Some(oc.name.clone());
                if oc.generated != sc.generated || !oc.data_type.eq_ignore_ascii_case(&sc.data_type) {
                    extra_warnings.push(designer::Warning {
                        level: "warn".into(),
                        message: format!("Kolom generated '{}' berbeda dengan sumber — sesuaikan manual di SQL Query.", oc.name),
                    });
                }
                desired_cols.push(keep);
                continue;
            }
            let mut nc = sc.clone();
            nc.name = oc.name.clone();
            nc.original = Some(oc.name.clone());
            if ignore_collation {
                nc.collation = oc.collation.clone();
            } else if nc.collation.is_empty() {
                nc.collation = desired_collation.clone();
            }
            if pgx && is_serial_default(sc) && is_serial_default(oc) {
                // Sama-sama serial: pertahankan sequence milik tabel tujuan (nama sequence memuat schema).
                nc.default_value = oc.default_value.clone();
            } else if pgx && serial_to_identity(&mut nc) {
                extra_warnings.push(designer::Warning {
                    level: "warn".into(),
                    message: format!(
                        "Kolom '{}' memakai serial di sumber; di tujuan dijadikan IDENTITY (sequence serial milik schema sumber).",
                        nc.name
                    ),
                });
            }
            let render =
                |c: &designer::ColumnDef, coll: &str| if pgx { designer_pg::render_column(c) } else { designer::render_column(c, coll) };
            if let (Ok(old_sql), Ok(new_sql)) = (render(oc, &tgt.collation), render(&nc, &desired_collation)) {
                if old_sql != new_sql {
                    changes.push(format!("~ Ubah kolom {} ({})", nc.name, col_type_label(&nc)));
                }
            }
            desired_cols.push(nc);
        } else if !include_drops {
            let mut keep = oc.clone();
            keep.original = Some(oc.name.clone());
            desired_cols.push(keep);
        } else {
            changes.push(format!("- Hapus kolom {}", oc.name));
        }
    }
    for sc in &src.columns {
        if tgt.columns.iter().any(|oc| oc.name.eq_ignore_ascii_case(&sc.name)) {
            continue;
        }
        if !sc.generated.is_empty() {
            extra_warnings.push(designer::Warning {
                level: "warn".into(),
                message: format!("Kolom generated '{}' di sumber tidak dapat ditambah otomatis oleh Structure Sync.", sc.name),
            });
            continue;
        }
        let mut nc = sc.clone();
        nc.original = None;
        if ignore_collation {
            nc.collation.clear();
        }
        if pgx && serial_to_identity(&mut nc) {
            extra_warnings.push(designer::Warning {
                level: "warn".into(),
                message: format!("Kolom baru '{}' memakai serial di sumber; dibuat sebagai IDENTITY di tujuan.", nc.name),
            });
        }
        changes.push(format!("+ Kolom {} ({})", nc.name, col_type_label(&nc)));
        desired_cols.push(nc);
    }

    // ---- Index
    let mut desired_indexes: Vec<designer::IndexDef> = Vec::new();
    for oi in &tgt.indexes {
        if let Some(si) = src.indexes.iter().find(|i| index_matches(i, oi)) {
            let mut ni = si.clone();
            ni.original = Some(oi.name.clone());
            if oi.kind == "PRIMARY" {
                // MySQL: selalu "PRIMARY". PostgreSQL: pertahankan nama constraint PK milik tujuan (jangan DROP+ADD tanpa perubahan).
                ni.name = if pgx { oi.name.clone() } else { "PRIMARY".into() };
            }
            if !index_same(oi, &ni) {
                changes.push(format!("~ Ubah index {} ({})", ni.name, ni.columns.join(", ")));
            }
            desired_indexes.push(ni);
        } else if !include_drops {
            // Pastikan semua kolom index tetap ada di desired_cols
            let all_cols_kept = oi.columns.iter().all(|c| {
                let base = c.split('(').next().unwrap_or(c);
                desired_cols.iter().any(|dc| dc.name.eq_ignore_ascii_case(base))
            });
            if all_cols_kept {
                let mut keep = oi.clone();
                keep.original = Some(oi.name.clone());
                desired_indexes.push(keep);
            } else {
                changes.push(format!("- Hapus index {}", oi.name));
            }
        } else {
            changes.push(format!("- Hapus index {}", oi.name));
        }
    }
    for si in &src.indexes {
        if tgt.indexes.iter().any(|oi| index_matches(si, oi)) {
            continue;
        }
        let mut ni = si.clone();
        ni.original = None;
        changes.push(format!("+ {} {} ({})", ni.kind, ni.name, ni.columns.join(", ")));
        desired_indexes.push(ni);
    }

    // ---- Foreign Key
    let mut desired_fks: Vec<designer::FkDef> = Vec::new();
    for of in &tgt.fks {
        if let Some(sf) = src.fks.iter().find(|f| f.name.eq_ignore_ascii_case(&of.name)) {
            let mut nf = sf.clone();
            nf.original = Some(of.name.clone());
            if nf.columns != of.columns
                || !nf.ref_table.eq_ignore_ascii_case(&of.ref_table)
                || nf.ref_columns != of.ref_columns
                || !nf.on_delete.eq_ignore_ascii_case(&of.on_delete)
                || !nf.on_update.eq_ignore_ascii_case(&of.on_update)
            {
                changes.push(format!("~ Ubah FK {} → {}", nf.name, nf.ref_table));
            }
            desired_fks.push(nf);
        } else if !include_drops {
            let all_cols_kept = of.columns.iter().all(|c| desired_cols.iter().any(|dc| dc.name.eq_ignore_ascii_case(c)));
            if all_cols_kept {
                let mut keep = of.clone();
                keep.original = Some(of.name.clone());
                desired_fks.push(keep);
            } else {
                changes.push(format!("- Hapus FK {}", of.name));
            }
        } else {
            changes.push(format!("- Hapus FK {}", of.name));
        }
    }
    for sf in &src.fks {
        if tgt.fks.iter().any(|of| of.name.eq_ignore_ascii_case(&sf.name)) {
            continue;
        }
        let mut nf = sf.clone();
        nf.original = None;
        changes.push(format!("+ FK {} → {}", nf.name, nf.ref_table));
        desired_fks.push(nf);
    }

    let desired = designer::TableDesign {
        name: tgt.name.clone(),
        original: Some(tgt.name.clone()),
        engine: desired_engine,
        collation: desired_collation,
        comment: src.comment.clone(),
        columns: desired_cols,
        indexes: desired_indexes,
        fks: desired_fks,
        index_concurrently: false,
    };

    let plan = if pgx { designer_pg::plan_alter(tgt_db, tgt, &desired)? } else { designer::plan_alter(tgt_db, tgt, &desired)? };
    if plan.statements.is_empty() {
        return Ok(TableDiff {
            table: tgt.name.clone(),
            status: "SAME".into(),
            changes: Vec::new(),
            statements: Vec::new(),
            warnings: extra_warnings,
            destructive: false,
        });
    }

    let mut warnings = plan.warnings;
    warnings.extend(extra_warnings);
    let destructive = plan.needs_confirm || plan.statements.iter().any(|s| is_destructive_sql(s));

    Ok(TableDiff { table: tgt.name.clone(), status: "DIFF".into(), changes, statements: plan.statements, warnings, destructive })
}

pub fn compare(req: &DiffReq, emit: &dyn Fn(transfer::Progress)) -> Result<DiffReport, String> {
    designer::check_name("database", &req.src_db)?;
    designer::check_name("database", &req.tgt_db)?;
    if req.src_conn == req.tgt_conn && req.src_db == req.tgt_db {
        return Err("Database sumber dan tujuan identik.".into());
    }
    let t0 = Instant::now();
    transfer::CANCEL.store(false, Ordering::SeqCst);

    let sc = store::get(&req.src_conn)?;
    let tc = store::get(&req.tgt_conn)?;
    if sc.engine_kind() == Engine::Postgres || tc.engine_kind() == Engine::Postgres {
        if sc.engine_kind() != tc.engine_kind() {
            return Err("Bandingkan Skema PostgreSQL hanya bisa antar server PostgreSQL (tipe dan DDL antar engine berbeda).".into());
        }
        return crate::diff_pg::compare(req, &sc, &tc, emit);
    }
    crate::driver::require_mysql_family(&sc, "Bandingkan Skema")?;
    crate::driver::require_mysql_family(&tc, "Bandingkan Skema")?;
    let mut sconn = db::pooled(&sc)?;
    let mut tconn = db::pooled(&tc)?;

    let src_tables: Vec<String> =
        db::tables(&mut sconn, &req.src_db)?.into_iter().filter(|t| t.table_type == "BASE TABLE").map(|t| t.name).collect();
    let tgt_tables: Vec<String> =
        db::tables(&mut tconn, &req.tgt_db)?.into_iter().filter(|t| t.table_type == "BASE TABLE").map(|t| t.name).collect();

    let mut all_names: BTreeSet<String> = BTreeSet::new();
    for n in &src_tables {
        all_names.insert(n.clone());
    }
    for n in &tgt_tables {
        if !src_tables.iter().any(|s| s.eq_ignore_ascii_case(n)) {
            all_names.insert(n.clone());
        }
    }
    let filter_names: Vec<String> =
        all_names.into_iter().filter(|n| req.tables.is_empty() || req.tables.iter().any(|f| f.eq_ignore_ascii_case(n))).collect();

    let total = filter_names.len() as u64;
    let mut diffs: Vec<TableDiff> = Vec::with_capacity(filter_names.len());

    for (idx, tbl) in filter_names.iter().enumerate() {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err("Perbandingan skema dibatalkan.".into());
        }
        emit(transfer::Progress {
            job: "diff".into(),
            stage: "diff".into(),
            done: (idx + 1) as u64,
            total,
            message: format!("Membandingkan {}/{}: {}…", idx + 1, filter_names.len(), tbl),
        });

        let src_match = src_tables.iter().find(|n| n.eq_ignore_ascii_case(tbl));
        let tgt_match = tgt_tables.iter().find(|n| n.eq_ignore_ascii_case(tbl));

        match (src_match, tgt_match) {
            (Some(sn), Some(tn)) => {
                let s_design = designer::load_table(&mut sconn, &req.src_db, sn)?;
                let t_design = designer::load_table(&mut tconn, &req.tgt_db, tn)?;
                diffs.push(diff_table_designs(
                    &req.tgt_db,
                    &s_design,
                    &t_design,
                    req.include_drops,
                    req.ignore_collation,
                    req.ignore_engine,
                )?);
            }
            (Some(sn), None) => {
                let mut s_design = designer::load_table(&mut sconn, &req.src_db, sn)?;
                clear_design_originals(&mut s_design, req.ignore_collation, req.ignore_engine);
                let changes = vec![format!("+ Buat tabel baru ({} kolom)", s_design.columns.len())];
                match designer::plan_create(&req.tgt_db, &s_design) {
                    Ok(plan) => diffs.push(TableDiff {
                        table: sn.clone(),
                        status: "ONLY_SRC".into(),
                        changes,
                        statements: plan.statements,
                        warnings: plan.warnings,
                        destructive: false,
                    }),
                    Err(e) => diffs.push(TableDiff {
                        table: sn.clone(),
                        status: "ONLY_SRC".into(),
                        changes,
                        statements: Vec::new(),
                        warnings: vec![designer::Warning {
                            level: "warn".into(),
                            message: format!("Tidak bisa membuat DDL otomatis: {e}"),
                        }],
                        destructive: false,
                    }),
                }
            }
            (None, Some(tn)) => {
                if req.include_drops {
                    diffs.push(TableDiff {
                        table: tn.clone(),
                        status: "ONLY_TGT".into(),
                        changes: vec!["- Hapus tabel (tidak ada di sumber)".into()],
                        statements: vec![format!("DROP TABLE {}", fq(&req.tgt_db, tn))],
                        warnings: vec![designer::Warning {
                            level: "danger".into(),
                            message: format!("Tabel {tn} beserta SELURUH datanya akan dihapus permanen."),
                        }],
                        destructive: true,
                    });
                } else {
                    diffs.push(TableDiff {
                        table: tn.clone(),
                        status: "ONLY_TGT".into(),
                        changes: vec!["Hanya ada di tujuan (tidak dihapus; aktifkan opsi DROP untuk menghapus)".into()],
                        statements: Vec::new(),
                        warnings: Vec::new(),
                        destructive: false,
                    });
                }
            }
            (None, None) => {}
        }
    }

    let rank = |st: &str| match st {
        "ONLY_SRC" => 0,
        "DIFF" => 1,
        "ONLY_TGT" => 2,
        _ => 3,
    };
    diffs.sort_by(|a, b| rank(&a.status).cmp(&rank(&b.status)).then_with(|| a.table.cmp(&b.table)));

    let same = diffs.iter().filter(|d| d.status == "SAME").count();
    let only_src = diffs.iter().filter(|d| d.status == "ONLY_SRC").count();
    let only_tgt = diffs.iter().filter(|d| d.status == "ONLY_TGT").count();
    let modified = diffs.iter().filter(|d| d.status == "DIFF").count();

    Ok(DiffReport {
        src_db: req.src_db.clone(),
        tgt_db: req.tgt_db.clone(),
        duration_ms: t0.elapsed().as_millis() as u64,
        same,
        only_src,
        only_tgt,
        modified,
        tables: diffs,
    })
}

pub fn apply_sync(req: &SyncReq) -> Result<SyncResult, String> {
    designer::check_name("database", &req.tgt_db)?;
    let stmts: Vec<String> = req.statements.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if stmts.is_empty() {
        return Err("Tidak ada perintah SQL yang dipilih untuk dijalankan.".into());
    }
    for s in &stmts {
        let up = s.to_uppercase();
        if up.contains("DROP DATABASE") || up.contains("DROP SCHEMA") {
            return Err("Perintah DROP DATABASE/SCHEMA tidak diizinkan melalui Structure Sync.".into());
        }
    }
    if stmts.iter().any(|s| is_destructive_sql(s)) && !req.confirm_destructive {
        return Err("Sinkronisasi memuat perintah destruktif / ubah tipe kolom dan membutuhkan konfirmasi eksplisit.".into());
    }

    let t0 = Instant::now();
    let tc = store::get(&req.tgt_conn)?;
    if tc.engine_kind() == Engine::Postgres {
        return crate::diff_pg::apply(&tc, stmts);
    }
    crate::driver::require_mysql_family(&tc, "Sinkronisasi Skema")?;
    let mut conn = db::connect(&tc, Some(&req.tgt_db))?;
    db::enforce_strict(&mut conn)?;

    let mut res = SyncResult { ok: true, executed: Vec::new(), error: None, failed_statement: None, duration_ms: 0 };
    for s in stmts {
        match conn.query_drop(&s) {
            Ok(_) => res.executed.push(s),
            Err(e) => {
                res.ok = false;
                res.error = Some(e.to_string());
                res.failed_statement = Some(s);
                break;
            }
        }
    }
    res.duration_ms = t0.elapsed().as_millis() as u64;
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, data_type: &str, length: &str, nullable: bool) -> designer::ColumnDef {
        designer::ColumnDef {
            name: name.into(),
            original: Some(name.into()),
            data_type: data_type.into(),
            length: length.into(),
            nullable,
            default_kind: "none".into(),
            ..Default::default()
        }
    }

    fn base_table(cols: Vec<designer::ColumnDef>, collation: &str) -> designer::TableDesign {
        designer::TableDesign {
            name: "pegawai".into(),
            original: Some("pegawai".into()),
            engine: "InnoDB".into(),
            collation: collation.into(),
            columns: cols,
            indexes: vec![designer::IndexDef {
                name: "PRIMARY".into(),
                original: Some("PRIMARY".into()),
                kind: "PRIMARY".into(),
                columns: vec!["id".into()],
                constraint: false,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn diff_detects_add_modify_and_respects_include_drops() {
        let mut src = base_table(
            vec![col("id", "BIGINT", "", false), col("nama", "VARCHAR", "120", false), col("status", "VARCHAR", "20", true)],
            "utf8mb4_unicode_ci",
        );
        src.columns[0].unsigned = true;
        src.columns[0].auto_increment = true;

        let mut tgt = base_table(
            vec![col("id", "BIGINT", "", false), col("nama", "VARCHAR", "60", false), col("lama", "INT", "", true)],
            "utf8mb4_unicode_ci",
        );
        tgt.columns[0].unsigned = true;
        tgt.columns[0].auto_increment = true;

        // Aman (default): tidak menghapus kolom `lama`, hanya ubah `nama` & tambah `status`.
        let safe_diff = diff_table_designs("db_tgt", &src, &tgt, false, true, false).unwrap();
        assert_eq!(safe_diff.status, "DIFF");
        assert!(safe_diff.destructive); // mengubah panjang kolom `nama` memicu strict confirm
        let sql_safe = safe_diff.statements.join("\n");
        assert!(sql_safe.contains("CHANGE COLUMN `nama`"));
        assert!(sql_safe.contains("ADD COLUMN `status`"));
        assert!(!sql_safe.contains("DROP COLUMN `lama`"));

        // Dengan DROP aktif: kolom `lama` ikut dihapus.
        let drop_diff = diff_table_designs("db_tgt", &src, &tgt, true, true, false).unwrap();
        let sql_drop = drop_diff.statements.join("\n");
        assert!(sql_drop.contains("DROP COLUMN `lama`"));
        assert!(drop_diff.destructive);
    }

    #[test]
    fn diff_ignores_collation_when_requested() {
        let mut src = base_table(vec![col("id", "BIGINT", "", false), col("nama", "VARCHAR", "60", false)], "utf8mb4_unicode_ci");
        src.columns[1].collation = "utf8mb4_unicode_ci".into();
        let mut tgt = base_table(vec![col("id", "BIGINT", "", false), col("nama", "VARCHAR", "60", false)], "utf8mb4_general_ci");
        tgt.columns[1].collation = "utf8mb4_general_ci".into();

        let d_ign = diff_table_designs("db_tgt", &src, &tgt, false, true, false).unwrap();
        assert_eq!(d_ign.status, "SAME");
        assert!(d_ign.statements.is_empty());

        let d_strict = diff_table_designs("db_tgt", &src, &tgt, false, false, false).unwrap();
        assert_eq!(d_strict.status, "DIFF");
        assert!(d_strict.statements.join("\n").contains("DEFAULT COLLATE=utf8mb4_unicode_ci"));
    }

    #[test]
    fn sync_requires_confirm_for_destructive_sql() {
        let req = SyncReq {
            tgt_conn: "missing-conn".into(),
            tgt_db: "test_db".into(),
            statements: vec!["DROP TABLE `test_db`.`old_tmp`".into()],
            confirm_destructive: false,
        };
        let err = apply_sync(&req).unwrap_err();
        assert!(err.contains("konfirmasi"));
    }
}
