//! Data Transfer: pindahkan banyak tabel sekaligus ke tabel tujuan yang SUDAH ADA (engine sama maupun berbeda).
//!
//! Modul ini hanya merencanakan: memasangkan tabel & kolom, mengurutkan tabel menurut foreign key tujuan
//! (induk dulu), dan menolak kombinasi yang berbahaya. Validasi isi, penulisan (1 transaksi per tabel), dan
//! verifikasi checksum memakai mesin Transfer Kustom lewat `pipeline::preflight_steps` / `run_steps`.

use crate::db::ColInfo;
use crate::driver::Engine;
use crate::pipeline::{self, PipelinePreflightReport, PipelineReport, RunMeta, Step};
use crate::store;
use crate::transfer::{self, Mapping, Progress, TransferSpec};
use crate::xtransfer::{open_conn, EngineConn, FkRef};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Deserialize)]
pub struct PlanPair {
    pub src_table: String,
    /// None = cari tabel tujuan yang namanya sama.
    #[serde(default)]
    pub tgt_table: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlanReq {
    pub src_conn: String,
    pub src_db: String,
    pub tgt_conn: String,
    pub tgt_db: String,
    /// Kosong = semua tabel sumber.
    #[serde(default)]
    pub tables: Vec<PlanPair>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanCol {
    pub target: String,
    pub target_type: String,
    pub required: bool,
    /// Kolom sumber yang namanya sama; kosong = tidak diisi.
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanTable {
    pub src_table: String,
    pub rows_estimate: u64,
    pub src_columns: Vec<String>,
    /// Kosong = tidak ada tabel tujuan yang cocok.
    pub tgt_table: String,
    pub columns: Vec<PlanCol>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub tables: Vec<PlanTable>,
    pub tgt_tables: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColPair {
    pub target: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableItem {
    pub src_table: String,
    pub tgt_table: String,
    /// "append" (INSERT) | "ignore" (lewati duplikat) | "upsert" | "empty" (kosongkan lalu isi)
    pub action: String,
    pub columns: Vec<ColPair>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultiSpec {
    pub src_conn: String,
    pub src_db: String,
    pub tgt_conn: String,
    pub tgt_db: String,
    pub tables: Vec<TableItem>,
    /// Kolom tanggal tujuan yang boleh NULL: 0000-00-00 → NULL.
    #[serde(default)]
    pub fix_zero_dates: bool,
    #[serde(default)]
    pub stop_on_error: bool,
    /// Wajib true bila ada tabel dengan `action` = "empty".
    #[serde(default)]
    pub confirm_overwrite: bool,
}

/// Cocokkan nama persis dulu, lalu tanpa membedakan huruf besar/kecil.
fn find_name<'a>(names: impl Iterator<Item = &'a str> + Clone, want: &str) -> Option<&'a str> {
    names.clone().find(|n| *n == want).or_else(|| {
        let low = want.to_lowercase();
        names.clone().find(|n| n.to_lowercase() == low)
    })
}

fn match_columns(src: &[ColInfo], tgt: &[ColInfo]) -> Vec<PlanCol> {
    tgt.iter()
        .filter(|c| !c.is_generated())
        .map(|c| PlanCol {
            target: c.name.clone(),
            target_type: c.col_type.clone(),
            required: c.is_required(),
            source: find_name(src.iter().map(|s| s.name.as_str()), &c.name).unwrap_or_default().to_string(),
        })
        .collect()
}

/// Pasangkan tabel & kolom menurut nama (hanya membaca metadata).
pub fn plan(req: &PlanReq) -> Result<Plan, String> {
    let sc = store::get(&req.src_conn)?;
    let tc = store::get(&req.tgt_conn)?;
    let base = |c, db: &str| -> Result<Vec<crate::db::TableInfo>, String> {
        Ok(crate::driver::tables(c, db)?.into_iter().filter(|t| t.table_type == "BASE TABLE").collect())
    };
    let src_tables = base(&sc, &req.src_db)?;
    let tgt_tables: Vec<String> = base(&tc, &req.tgt_db)?.into_iter().map(|t| t.name).collect();
    let mut src = open_conn(&sc, Some(&req.src_db))?;
    let mut tgt = open_conn(&tc, Some(&req.tgt_db))?;
    let mut tables = Vec::new();
    for t in &src_tables {
        let pair = req.tables.iter().find(|p| p.src_table == t.name);
        if pair.is_none() && !req.tables.is_empty() {
            continue;
        }
        let want = pair.and_then(|p| p.tgt_table.as_deref()).unwrap_or(&t.name);
        let tgt_table = find_name(tgt_tables.iter().map(String::as_str), want).unwrap_or_default().to_string();
        let src_cols = src.conn.columns(&req.src_db, &t.name)?;
        let columns = if tgt_table.is_empty() { vec![] } else { match_columns(&src_cols, &tgt.conn.columns(&req.tgt_db, &tgt_table)?) };
        tables.push(PlanTable {
            src_table: t.name.clone(),
            rows_estimate: t.rows_estimate,
            src_columns: src_cols.into_iter().map(|c| c.name).collect(),
            tgt_table,
            columns,
        });
    }
    Ok(Plan { tables, tgt_tables })
}

/// Urutkan indeks `targets` agar tabel induk (yang dirujuk FK) didahulukan; selain itu urutan asli dipertahankan.
/// Tabel yang saling merujuk (siklus) ditaruh menurut urutan asli.
fn fk_order(targets: &[&str], fks: &[(usize, usize)]) -> Vec<usize> {
    let mut left: Vec<usize> = (0..targets.len()).collect();
    let mut out = Vec::with_capacity(targets.len());
    while !left.is_empty() {
        let pos =
            left.iter().position(|i| !fks.iter().any(|(child, parent)| child == i && parent != i && left.contains(parent))).unwrap_or(0);
        out.push(left.remove(pos));
    }
    out
}

fn to_spec(spec: &MultiSpec, t: &TableItem, tgt_cols: &[ColInfo]) -> Result<TransferSpec, String> {
    let write_mode = match t.action.as_str() {
        "append" | "empty" => "INSERT",
        "ignore" => "INSERT_IGNORE",
        "upsert" => "UPSERT",
        a => return Err(tr!("Perlakuan tabel '{a}' tidak dikenal.", "Unknown table action '{a}'.")),
    };
    let zero_dates = |col: &str| spec.fix_zero_dates && tgt_cols.iter().any(|c| c.name == col && c.class == "date" && c.nullable);
    Ok(TransferSpec {
        src_conn: spec.src_conn.clone(),
        src_db: spec.src_db.clone(),
        src_table: t.src_table.clone(),
        joins: vec![],
        tgt_conn: spec.tgt_conn.clone(),
        tgt_db: spec.tgt_db.clone(),
        tgt_table: t.tgt_table.clone(),
        where_clause: String::new(),
        write_mode: write_mode.into(),
        truncate_first: t.action == "empty",
        confirm_overwrite: t.action == "empty" && spec.confirm_overwrite,
        atomic: true,
        batch_size: 1000,
        limit: 0,
        mappings: t
            .columns
            .iter()
            .filter(|c| !c.source.is_empty())
            .map(|c| Mapping {
                target: c.target.clone(),
                mode: "column".into(),
                sources: vec![c.source.clone()],
                transforms: if zero_dates(&c.target) { vec!["zero_date_null".into()] } else { vec![] },
                ..Default::default()
            })
            .collect(),
        confirm_skip: false,
    })
}

/// Alasan tabel `i` tidak boleh dikosongkan: DELETE pada tabel induk ditolak server, atau lebih buruk,
/// ON DELETE CASCADE / SET NULL ikut mengubah tabel anak yang tidak dipilih pengguna.
fn empty_blocked(
    tgt: &mut EngineConn,
    tgt_db: &str,
    table: &str,
    fks: &[FkRef],
    same: &dyn Fn(&str, &str) -> bool,
    earlier: &[&str],
) -> Result<Option<String>, String> {
    for fk in fks.iter().filter(|f| same(&f.parent, table)) {
        let in_db = same(&fk.child_db, tgt_db);
        if in_db && same(&fk.child, table) {
            continue;
        }
        // `earlier`: tabel anak yang diisi lebih dulu dalam proses ini (hanya mungkin pada FK melingkar).
        if (in_db && earlier.iter().any(|e| same(e, &fk.child))) || tgt.has_rows(&fk.child_db, &fk.child)? {
            let child = if in_db { fk.child.clone() } else { format!("{}.{}", fk.child_db, fk.child) };
            return Ok(Some(tr!(
                "Tabel tidak bisa dikosongkan: baris di `{child}` merujuk tabel ini lewat foreign key dan bisa ikut terhapus. Kosongkan `{child}` dulu, atau pakai UPSERT.",
                "The table cannot be emptied: rows in `{child}` reference it through a foreign key and could be deleted too. Empty `{child}` first, or use UPSERT."
            )));
        }
    }
    Ok(None)
}

/// Susun langkah dari keadaan server saat ini. Dipanggil ulang saat eksekusi, bukan memakai hasil validasi di UI.
fn prepare(spec: &MultiSpec) -> Result<Vec<Step>, String> {
    if spec.tables.is_empty() {
        return Err(tr!("Pilih minimal satu tabel.", "Select at least one table."));
    }
    let sc = store::get(&spec.src_conn)?;
    let tc = store::get(&spec.tgt_conn)?;
    let mut src = open_conn(&sc, Some(&spec.src_db))?;
    let mut tgt = open_conn(&tc, Some(&spec.tgt_db))?;
    // PostgreSQL membedakan huruf besar/kecil. Engine lain dianggap tidak (paling ketat, aman untuk semua server).
    let exact = tc.engine_kind() == Engine::Postgres;
    let same = |a: &str, b: &str| a == b || (!exact && a.to_lowercase() == b.to_lowercase());

    let src_names: Vec<&str> = spec.tables.iter().map(|t| t.src_table.as_str()).collect();
    let targets: Vec<&str> = spec.tables.iter().map(|t| t.tgt_table.as_str()).collect();
    let fks = tgt.conn.foreign_keys_to(&spec.tgt_db)?;
    let edges: Vec<(usize, usize)> = fks
        .iter()
        .filter(|f| same(&f.child_db, &spec.tgt_db))
        .filter_map(|f| Some((targets.iter().position(|t| same(t, &f.child))?, targets.iter().position(|t| same(t, &f.parent))?)))
        .collect();

    let mut steps = Vec::new();
    let mut done: Vec<&str> = Vec::new();
    for i in fk_order(&targets, &edges) {
        let t = &spec.tables[i];
        let mut step = Step {
            id: t.src_table.clone(),
            name: t.src_table.clone(),
            enabled: true,
            source: format!("{}.{}", spec.src_db, t.src_table),
            target: format!("{}.{}", spec.tgt_db, t.tgt_table),
            spec: None,
            blocked: None,
        };
        if t.tgt_table.trim().is_empty() {
            return Err(tr!("Tabel tujuan untuk '{}' belum dipilih.", "No target table selected for '{}'.", t.src_table));
        }
        let ts = to_spec(spec, t, &tgt.conn.columns(&spec.tgt_db, &t.tgt_table)?)?;
        step.blocked = if ts.mappings.is_empty() {
            Some(tr!("Tidak ada kolom yang dipasangkan.", "No columns are matched."))
        } else if targets.iter().enumerate().any(|(j, o)| j != i && same(o, &t.tgt_table)) {
            Some(tr!(
                "Tabel tujuan `{}` dipakai lebih dari satu tabel sumber.",
                "Target table `{}` is used by more than one source table.",
                t.tgt_table
            ))
        } else if crate::xtransfer::is_source_table(&mut src.conn, &spec.src_db, &src_names, &mut tgt.conn, &spec.tgt_db, &t.tgt_table)? {
            Some(tr!(
                "Tabel tujuan `{}` juga menjadi tabel sumber dalam transfer ini (database yang sama).",
                "Target table `{}` is also a source table in this transfer (same database).",
                t.tgt_table
            ))
        } else if ts.truncate_first {
            empty_blocked(&mut tgt.conn, &spec.tgt_db, &t.tgt_table, &fks, &same, &done)?
        } else {
            None
        };
        step.spec = Some(ts);
        done.push(&t.tgt_table);
        steps.push(step);
    }
    Ok(steps)
}

pub fn preflight(spec: &MultiSpec, progress: &dyn Fn(Progress)) -> Result<PipelinePreflightReport, String> {
    transfer::CANCEL.store(false, Ordering::SeqCst);
    // Validasi tidak menulis apa pun: konfirmasi pengosongan belum diperlukan di sini.
    let spec = MultiSpec { confirm_overwrite: true, ..spec.clone() };
    Ok(pipeline::preflight_steps(&prepare(&spec)?, true, "multi_preflight", progress))
}

pub fn run(spec: &MultiSpec, job: &str, progress: &dyn Fn(Progress)) -> Result<PipelineReport, String> {
    let steps = prepare(spec)?;
    let name = format!("{} → {}", spec.src_db, spec.tgt_db);
    pipeline::run_steps(&steps, &RunMeta { kind: "multi", name: &name, stop_on_error: spec.stop_on_error }, job, progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, extra: &str, nullable: bool) -> ColInfo {
        ColInfo {
            name: name.into(),
            col_type: "int".into(),
            data_type: "int".into(),
            nullable,
            key: String::new(),
            default: None,
            extra: extra.into(),
            max_len: None,
            class: "num".into(),
        }
    }

    #[test]
    fn columns_matched_by_name() {
        let src = [col("ID", "", false), col("nama", "", true), col("lama", "", true)];
        let tgt = [col("id", "", false), col("nama", "", true), col("total", "STORED GENERATED", true), col("baru", "", false)];
        let m = match_columns(&src, &tgt);
        let got: Vec<(&str, &str)> = m.iter().map(|c| (c.target.as_str(), c.source.as_str())).collect();
        assert_eq!(got, [("id", "ID"), ("nama", "nama"), ("baru", "")]);
        assert!(m[2].required);
        // Nama persis menang atas yang hanya beda huruf besar/kecil.
        assert_eq!(find_name(["A", "a"].into_iter(), "a"), Some("a"));
    }

    #[test]
    fn parents_come_first_and_cycles_terminate() {
        let t = ["detail", "nota", "pelanggan", "bebas"];
        assert_eq!(fk_order(&t, &[(0, 1), (1, 2), (1, 1)]), [2, 1, 0, 3]);
        let mut cyc = fk_order(&t, &[(0, 1), (1, 0), (2, 0)]);
        assert!(cyc.iter().position(|i| *i == 0) < cyc.iter().position(|i| *i == 2));
        cyc.sort();
        assert_eq!(cyc, [0, 1, 2, 3]);
    }
}
