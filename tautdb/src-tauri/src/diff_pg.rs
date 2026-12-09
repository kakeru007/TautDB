//! Structure Sync (Schema Diff) untuk PostgreSQL → PostgreSQL.
//!
//! Pembanding inti dipakai bersama MariaDB/MySQL (`diff::diff_designs`); modul ini menangani yang khusus PostgreSQL:
//! daftar tabel (tanpa partisi), urutan pembuatan tabel baru menurut foreign key, index khusus (GIN/parsial/berekspresi)
//! dan CHECK/exclusion yang tidak dimodelkan Designer, serta eksekusi SATU transaksi (gagal = ROLLBACK semuanya).

use crate::clone_pg::retarget_indexdef;
use crate::designer::{TableDesign, Warning};
use crate::designer_pg;
use crate::diff::{diff_designs, serial_to_identity, DiffReport, DiffReq, SyncResult, TableDiff};
use crate::driver::{pg, Engine};
use crate::store::ConnConfig;
use crate::transfer;
use postgres::Client;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering;
use std::time::Instant;

fn qi(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn warn(level: &str, message: impl Into<String>) -> Warning {
    Warning { level: level.into(), message: message.into() }
}

fn base_tables(c: &mut Client, schema: &str) -> Result<Vec<String>, String> {
    let rows = c
        .query(
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind = 'r' AND NOT c.relispartition ORDER BY c.relname",
            &[&schema],
        )
        .map_err(pg::pg_err)?;
    Ok(rows.into_iter().map(|r| r.get(0)).collect())
}

/// Index khusus (non-btree/parsial/berekspresi) dan CHECK/exclusion: (nama → definisi), definisi tanpa nama tabel.
struct Extras {
    indexes: BTreeMap<String, String>,
    checks: BTreeMap<String, String>,
}

fn extras(c: &mut Client, schema: &str, table: &str) -> Result<Extras, String> {
    let fq = format!("{}.{}", qi(schema), qi(table));
    let mut indexes = BTreeMap::new();
    for r in c
        .query(
            "SELECT ic.relname::text, pg_get_indexdef(i.indexrelid) FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid \
             JOIN pg_am am ON am.oid = ic.relam \
             WHERE i.indrelid = $1::text::regclass AND NOT i.indisprimary \
             AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid AND k.contype IN ('p', 'u', 'x')) \
             AND (i.indpred IS NOT NULL OR i.indexprs IS NOT NULL OR am.amname <> 'btree') ORDER BY 1",
            &[&fq],
        )
        .map_err(pg::pg_err)?
    {
        let (name, def): (String, String) = (r.get(0), r.get(1));
        indexes.insert(name, retarget_indexdef(&def, "T").unwrap_or(def));
    }
    let mut checks = BTreeMap::new();
    for r in c
        .query(
            "SELECT conname::text, pg_get_constraintdef(oid, true) FROM pg_constraint WHERE conrelid = $1::text::regclass AND contype IN ('c', 'x') ORDER BY 1",
            &[&fq],
        )
        .map_err(pg::pg_err)?
    {
        checks.insert(r.get::<_, String>(0), r.get::<_, String>(1));
    }
    Ok(Extras { indexes, checks })
}

/// Selisih index khusus & CHECK antara sumber dan tujuan (tidak disinkronkan otomatis untuk tabel yang sudah ada).
fn extras_changes(s: &Extras, t: &Extras) -> Vec<String> {
    let mut out = Vec::new();
    for (label, a, b) in [("index khusus", &s.indexes, &t.indexes), ("CHECK/exclusion", &s.checks, &t.checks)] {
        let names: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
        for n in names {
            match (a.get(n), b.get(n)) {
                (Some(_), None) => out.push(format!("+ {label} {n} hanya di sumber (tidak disinkronkan otomatis)")),
                (None, Some(_)) => out.push(format!("- {label} {n} hanya di tujuan (tidak dihapus)")),
                (Some(x), Some(y)) if x != y => out.push(format!("~ {label} {n} berbeda definisi (tidak disinkronkan otomatis)")),
                _ => {}
            }
        }
    }
    out
}

/// Tabel yang dirujuk FK harus dibuat lebih dulu. Urutan stabil; siklus dibiarkan berurutan alfabet.
fn order_by_fk(names: Vec<String>, deps: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let set: BTreeSet<&String> = names.iter().collect();
    let mut done: Vec<String> = Vec::new();
    let mut left = names.clone();
    while !left.is_empty() {
        let next =
            left.iter().position(|n| deps.get(n).map(|d| d.iter().all(|x| x == n || !set.contains(x) || done.contains(x))).unwrap_or(true));
        let i = next.unwrap_or(0);
        done.push(left.remove(i));
    }
    done
}

pub(crate) fn compare(req: &DiffReq, sc: &ConnConfig, tc: &ConnConfig, emit: &dyn Fn(transfer::Progress)) -> Result<DiffReport, String> {
    designer_pg::check_pg_name("schema", &req.src_db)?;
    designer_pg::check_pg_name("schema", &req.tgt_db)?;
    let t0 = Instant::now();
    let mut src = pg::connect(sc)?;
    let mut tgt = pg::connect(tc)?;
    // Sisi sumber hanya dibaca; search_path diarahkan agar definisi constraint sesama schema tidak dikualifikasi.
    src.batch_execute(&format!("SET default_transaction_read_only = on; SET search_path = {}, public", qi(&req.src_db)))
        .map_err(pg::pg_err)?;
    for (c, name, what) in [(&mut src, &req.src_db, "sumber"), (&mut tgt, &req.tgt_db, "tujuan")] {
        let ok = c.query_opt("SELECT 1 FROM pg_namespace WHERE nspname = $1", &[name]).map_err(pg::pg_err)?;
        if ok.is_none() {
            return Err(format!("Schema {what} '{name}' tidak ditemukan."));
        }
    }

    let src_tables = base_tables(&mut src, &req.src_db)?;
    let tgt_tables = base_tables(&mut tgt, &req.tgt_db)?;
    let mut all: BTreeSet<String> = src_tables.iter().cloned().collect();
    all.extend(tgt_tables.iter().cloned());
    let names: Vec<String> = all.into_iter().filter(|n| req.tables.is_empty() || req.tables.contains(n)).collect();
    let total = names.len() as u64;

    let mut diffs: Vec<TableDiff> = Vec::with_capacity(names.len());
    let mut fk_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (idx, tbl) in names.iter().enumerate() {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err("Perbandingan skema dibatalkan.".into());
        }
        emit(transfer::Progress {
            job: "diff".into(),
            stage: "diff".into(),
            done: (idx + 1) as u64,
            total,
            message: format!("Membandingkan {}/{}: {}…", idx + 1, names.len(), tbl),
        });
        let (in_src, in_tgt) = (src_tables.contains(tbl), tgt_tables.contains(tbl));
        match (in_src, in_tgt) {
            (true, true) => {
                let s_design = designer_pg::load_table(&mut src, &req.src_db, tbl)?;
                let t_design = designer_pg::load_table(&mut tgt, &req.tgt_db, tbl)?;
                let mut d =
                    diff_designs(Engine::Postgres, &req.tgt_db, &s_design, &t_design, req.include_drops, req.ignore_collation, true)?;
                let extra = extras_changes(&extras(&mut src, &req.src_db, tbl)?, &extras(&mut tgt, &req.tgt_db, tbl)?);
                if !extra.is_empty() {
                    d.warnings.push(warn("warn", "Index khusus (GIN/parsial/berekspresi) dan CHECK/exclusion tidak disinkronkan otomatis; sesuaikan manual di SQL Query."));
                    d.changes.extend(extra);
                    if d.status == "SAME" {
                        d.status = "DIFF".into();
                    }
                }
                diffs.push(d);
            }
            (true, false) => {
                let mut design: TableDesign = designer_pg::load_table(&mut src, &req.src_db, tbl)?;
                design.original = None;
                design.indexes.iter_mut().for_each(|i| i.original = None);
                design.fks.iter_mut().for_each(|f| f.original = None);
                let mut warnings = Vec::new();
                for c in design.columns.iter_mut() {
                    c.original = None;
                    if req.ignore_collation {
                        c.collation.clear();
                    }
                    if serial_to_identity(c) {
                        warnings
                            .push(warn("warn", format!("Kolom '{}' memakai serial di sumber; dibuat sebagai IDENTITY di tujuan.", c.name)));
                    }
                }
                fk_deps.insert(tbl.clone(), design.fks.iter().map(|f| f.ref_table.clone()).collect());
                let changes = vec![format!("+ Buat tabel baru ({} kolom)", design.columns.len())];
                match designer_pg::plan_create_opts(&req.tgt_db, &design, true) {
                    Ok(plan) => {
                        let mut statements = plan.statements;
                        warnings.extend(plan.warnings);
                        // Index khusus & CHECK/exclusion sumber ikut dibuat (Designer tidak memodelkannya).
                        let ex = extras(&mut src, &req.src_db, tbl)?;
                        let tfq = format!("{}.{}", qi(&req.tgt_db), qi(tbl));
                        for (n, def) in &ex.indexes {
                            match retarget_indexdef(def, &tfq) {
                                Some(sql) => statements.push(sql),
                                None => warnings.push(warn("warn", format!("Index {n} tidak bisa disalin otomatis: {def}"))),
                            }
                        }
                        for (n, def) in &ex.checks {
                            statements.push(format!("ALTER TABLE {tfq} ADD CONSTRAINT {} {def}", qi(n)));
                        }
                        diffs.push(TableDiff {
                            table: tbl.clone(),
                            status: "ONLY_SRC".into(),
                            changes,
                            statements,
                            warnings,
                            destructive: false,
                        });
                    }
                    Err(e) => {
                        warnings.push(warn("warn", format!("Tidak bisa membuat DDL otomatis: {e}")));
                        diffs.push(TableDiff {
                            table: tbl.clone(),
                            status: "ONLY_SRC".into(),
                            changes,
                            statements: vec![],
                            warnings,
                            destructive: false,
                        });
                    }
                }
            }
            (false, true) => {
                if req.include_drops {
                    diffs.push(TableDiff {
                        table: tbl.clone(),
                        status: "ONLY_TGT".into(),
                        changes: vec!["- Hapus tabel (tidak ada di sumber)".into()],
                        statements: vec![format!("DROP TABLE {}.{}", qi(&req.tgt_db), qi(tbl))],
                        warnings: vec![warn("danger", format!("Tabel {tbl} beserta SELURUH datanya akan dihapus permanen (tanpa CASCADE: gagal bila masih dirujuk objek lain)."))],
                        destructive: true,
                    });
                } else {
                    diffs.push(TableDiff {
                        table: tbl.clone(),
                        status: "ONLY_TGT".into(),
                        changes: vec!["Hanya ada di tujuan (tidak dihapus; aktifkan opsi DROP untuk menghapus)".into()],
                        statements: vec![],
                        warnings: vec![],
                        destructive: false,
                    });
                }
            }
            (false, false) => {}
        }
    }

    let rank = |st: &str| match st {
        "ONLY_SRC" => 0,
        "DIFF" => 1,
        "ONLY_TGT" => 2,
        _ => 3,
    };
    diffs.sort_by(|a, b| rank(&a.status).cmp(&rank(&b.status)).then_with(|| a.table.cmp(&b.table)));
    // Tabel baru: yang dirujuk FK dibuat lebih dulu (FK inline pada CREATE TABLE butuh tabel induk).
    let n_new = diffs.iter().take_while(|d| d.status == "ONLY_SRC").count();
    let new_names: Vec<String> = diffs[..n_new].iter().map(|d| d.table.clone()).collect();
    let ordered = order_by_fk(new_names, &fk_deps);
    let mut head: Vec<TableDiff> = diffs.drain(..n_new).collect();
    head.sort_by_key(|d| ordered.iter().position(|n| *n == d.table).unwrap_or(usize::MAX));
    diffs.splice(0..0, head);

    let count = |st: &str| diffs.iter().filter(|d| d.status == st).count();
    Ok(DiffReport {
        src_db: req.src_db.clone(),
        tgt_db: req.tgt_db.clone(),
        duration_ms: t0.elapsed().as_millis() as u64,
        same: count("SAME"),
        only_src: count("ONLY_SRC"),
        only_tgt: count("ONLY_TGT"),
        modified: count("DIFF"),
        tables: diffs,
    })
}

/// Jalankan semua statement dalam SATU transaksi: gagal di tengah = tidak ada yang berubah.
pub(crate) fn apply(tc: &ConnConfig, stmts: Vec<String>) -> Result<SyncResult, String> {
    let t0 = Instant::now();
    let r = designer_pg::exec_transaction(tc, &stmts)?;
    Ok(SyncResult {
        ok: r.error.is_none(),
        executed: r.executed,
        error: r.error,
        failed_statement: r.failed_statement,
        duration_ms: t0.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fk_order_puts_parents_first() {
        let mut deps = BTreeMap::new();
        deps.insert("a_items".to_string(), vec!["b_orders".to_string()]);
        deps.insert("b_orders".to_string(), vec!["c_cust".to_string()]);
        deps.insert("c_cust".to_string(), vec!["c_cust".to_string()]); // self-reference tidak menghalangi
        let out = order_by_fk(vec!["a_items".into(), "b_orders".into(), "c_cust".into()], &deps);
        assert_eq!(out, vec!["c_cust", "b_orders", "a_items"]);
        // Siklus tidak membuat loop tak berhingga.
        let mut cyc = BTreeMap::new();
        cyc.insert("x".to_string(), vec!["y".to_string()]);
        cyc.insert("y".to_string(), vec!["x".to_string()]);
        assert_eq!(order_by_fk(vec!["x".into(), "y".into()], &cyc).len(), 2);
    }
}
