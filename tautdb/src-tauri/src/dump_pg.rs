//! Export / Import file `.sql` (`.sql.gz`) untuk PostgreSQL — satu schema per file.
//!
//! Export:
//! - Seluruh pembacaan di dalam `REPEATABLE READ, READ ONLY` (snapshot konsisten).
//! - Isi file tidak memuat nama schema: `CREATE`/`INSERT` ditulis tanpa kualifikasi dan dijalankan dengan
//!   `search_path` = schema tujuan yang dipilih saat import. Rancangan tabel memakai jalur yang sama dengan Clone
//!   (serial → identity BY DEFAULT, tipe/default/generated/komentar), constraint unique/check/exclusion dan index
//!   sekunder persis dari server, foreign key setelah semua data, lalu fungsi/view/trigger (opsional) paling akhir.
//! - Data ditulis sebagai `INSERT … VALUES` (nilai dibaca sebagai teks lalu ditulis sebagai literal; server
//!   mengonversinya ke tipe kolom). Per tabel dicatat `-- ADS-VERIFY {json}` berisi jumlah baris + checksum per kolom
//!   dan per baris (hash md5 dari teks nilai, dijumlahkan sehingga tidak bergantung urutan baris).
//!
//! Import:
//! - Dibaca statement demi statement (streaming): string `'..'`, `E'..'`, `$tag$..$tag$`, identifier `".."`, komentar
//!   bersarang, `BEGIN ATOMIC`, dan blok `COPY … FROM stdin` (file `pg_dump` standar) dikenali.
//! - Dengan "berhenti di error pertama" (default) seluruh import berjalan dalam SATU transaksi: gagal = ROLLBACK,
//!   tidak ada yang berubah. Dengan "lanjutkan" tiap statement berdiri sendiri (tidak atomik).
//! - Hak akses ditulis sebagai blok DO yang hanya berlaku bila rolenya ada di tujuan. Owner, GRANT/REVOKE mentah, `CREATE/DROP DATABASE`, dan perintah transaksi dilewati. Statement berisiko (DROP,
//!   TRUNCATE, DELETE tanpa WHERE, …) hanya dijalankan dengan `confirm_destructive`.

use crate::clone::TableResult;
use crate::clone_pg::{self, qi};
use crate::clone_pg_objs::{self as objs, unqualify, PLACEHOLDER};
use crate::designer_pg;
use crate::driver::pg;
use crate::dump::{
    snippet, Counting, DumpReport, ExportSpec, ImportPreview, ImportSpec, Manifest, Sink, StmtError, MAX_ERRORS, MAX_STMT, TAG_DUMP,
    TAG_VERIFY,
};
use crate::query;
use crate::store::ConnConfig;
use crate::transfer::{self, Issue, Progress};
use postgres::{Client, SimpleQueryMessage};
use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// Pengaturan sesi yang dijalankan di awal file (dan dipakai ulang saat verifikasi) agar teks nilai identik di kedua sisi.
const SESSION_HEADER: [&str; 7] = [
    "SET client_encoding = 'UTF8'",
    "SET standard_conforming_strings = on",
    "SET check_function_bodies = off",
    "SET TIME ZONE 'UTC'",
    "SET DateStyle = 'ISO, YMD'",
    "SET extra_float_digits = 3",
    "SET IntervalStyle = 'postgres'",
];

fn ql(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

// --------------------------------------------------------------------------
// Checksum (sama di export dan verifikasi import)
// --------------------------------------------------------------------------

fn hash32(expr: &str) -> String {
    format!("('x' || substr(md5({expr}), 1, 8))::bit(32)::bigint")
}

/// Jumlah baris + checksum per kolom (NULL = 0) dan per baris. Penjumlahan tidak bergantung urutan baris.
fn table_checksum(c: &mut Client, schema: &str, table: &str, columns: &[String]) -> Result<Manifest, String> {
    let q: Vec<String> = columns.iter().map(|c| qi(c)).collect();
    let mut sel = vec!["count(*)::text".to_string()];
    for c in &q {
        sel.push(format!("coalesce(sum(CASE WHEN {c} IS NULL THEN 0 ELSE 1 + {} END), 0)::text", hash32(&format!("{c}::text"))));
    }
    sel.push(format!("coalesce(sum(1 + {}), 0)::text", hash32(&format!("ROW({})::text", q.join(", ")))));
    let sql = format!("SELECT {} FROM {}.{}", sel.join(", "), qi(schema), qi(table));
    let row = c.query_one(&sql, &[]).map_err(pg::pg_err)?;
    let v: Vec<String> = (0..sel.len()).map(|i| row.get::<_, Option<String>>(i).unwrap_or_default()).collect();
    Ok(Manifest {
        table: table.into(),
        rows: v[0].parse().unwrap_or(0),
        columns: columns.to_vec(),
        classes: columns.iter().map(|_| "pg".to_string()).collect(),
        checksums: v[1..].to_vec(),
    })
}

fn verify_table(c: &mut Client, schema: &str, m: &Manifest) -> TableResult {
    let mut res = TableResult { table: m.table.clone(), rows: m.rows, ..Default::default() };
    match table_checksum(c, schema, &m.table, &m.columns) {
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

// --------------------------------------------------------------------------
// Export
// --------------------------------------------------------------------------

/// Angka biasa (bukan NaN/Infinity) boleh ditulis tanpa kutip.
fn plain_number(v: &str) -> bool {
    !v.is_empty()
        && v.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E'))
        && v.bytes().any(|b| b.is_ascii_digit())
}

/// Literal untuk satu nilai (teks keluaran server). `standard_conforming_strings = on`: hanya `'` yang perlu digandakan.
fn literal(v: Option<&str>, numeric: bool) -> String {
    match v {
        None => "NULL".into(),
        Some(s) if numeric && plain_number(s) => s.to_string(),
        Some(s) => ql(s),
    }
}

/// Urutkan nama berdasarkan dependensi `(bergantung, yang_dibutuhkan)`; yang melingkar ditulis sesuai urutan awal.
fn order_by_deps(names: &[String], deps: &[(String, String)]) -> Vec<usize> {
    let idx = |n: &str| names.iter().position(|x| x == n);
    let need: Vec<Vec<usize>> = (0..names.len())
        .map(|i| deps.iter().filter(|(a, _)| a == &names[i]).filter_map(|(_, b)| idx(b)).filter(|&j| j != i).collect())
        .collect();
    let mut done = vec![false; names.len()];
    let mut order = Vec::with_capacity(names.len());
    while order.len() < names.len() {
        let ready: Vec<usize> = (0..names.len()).filter(|&i| !done[i] && need[i].iter().all(|&d| done[d])).collect();
        let pick: Vec<usize> = if ready.is_empty() { (0..names.len()).filter(|&i| !done[i]).collect() } else { ready };
        for i in pick {
            done[i] = true;
            order.push(i);
        }
    }
    order
}

pub(crate) fn export_inner(
    spec: &ExportSpec,
    c: &ConnConfig,
    part: &Path,
    job: &str,
    progress: &dyn Fn(Progress),
    rep: &mut DumpReport,
) -> Result<(), String> {
    let mut src = pg::connect(c)?;
    if src.query_opt("SELECT 1 FROM pg_namespace WHERE nspname = $1", &[&spec.db]).map_err(pg::pg_err)?.is_none() {
        return Err(tr!("Schema '{}' tidak ditemukan.", "Schema '{}' not found.", spec.db));
    }
    src.batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY").map_err(pg::pg_err)?;
    for s in SESSION_HEADER {
        src.batch_execute(s).map_err(pg::pg_err)?;
    }
    // Definisi dibaca dengan search_path = schema sumber: rujukan sesama schema tidak dikualifikasi.
    src.batch_execute(&format!("SET search_path = {}, public", qi(&spec.db))).map_err(pg::pg_err)?;
    let info = pg::server_info(&mut src)?;

    let all: Vec<(String, u64)> = src
        .query(
            "SELECT c.relname::text, GREATEST(c.reltuples::bigint, 0) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p') AND NOT c.relispartition ORDER BY c.relname",
            &[&spec.db],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| (r.get::<_, String>(0), r.get::<_, i64>(1).max(0) as u64))
        .collect();
    for t in &spec.tables {
        if !all.iter().any(|(n, _)| n == t) {
            return Err(tr!("Tabel \"{t}\" tidak ada di schema {}.", "Table \"{t}\" does not exist in schema {}.", spec.db));
        }
    }
    let list: Vec<(String, u64)> = all.into_iter().filter(|(n, _)| spec.tables.is_empty() || spec.tables.contains(n)).collect();
    if list.is_empty() && !spec.objects {
        return Err(tr!("Schema tidak punya tabel untuk di-export.", "The schema has no tables to export."));
    }
    rep.issues.extend(clone_pg::unsupported(&mut src, &spec.db));
    if spec.structure && !spec.objects {
        rep.issues.push(Issue::new(
            "info",
            "objek",
            &spec.db,
            tr!("Fungsi, view, dan trigger tidak ikut (opsi objek program mati); DEFAULT/CHECK yang memakai fungsi akan gagal saat import.", "Functions, views, and triggers are not included (program objects option is off); DEFAULT/CHECK clauses that use functions will fail on import."),
        ));
    }

    let mut out = Sink::create(part, crate::dump::is_gz_name(&spec.path))?;
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let header = serde_json::json!({
        "version": 1, "engine": "postgres", "db": spec.db, "server": info.version, "created": now,
        "structure": spec.structure, "data": spec.data, "objects": spec.objects, "tables": list.len(),
    });
    out.w(&format!(
        "-- TautDB — export schema \"{}\" (PostgreSQL)\n-- Server : {} ({})\n-- Waktu  : {now}\n-- Isi    : {}\n\
         -- Import : pilih schema tujuan; tipe & fungsi dulu, foreign key setelah semua data, view & trigger paling akhir.\n{TAG_DUMP}{header}\n\n",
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
        out.w("-- Hapus tabel lama\n")?;
        out.stmt(&format!("DROP TABLE IF EXISTS {}", list.iter().map(|(n, _)| qi(n)).collect::<Vec<_>>().join(", ")))?;
        out.w("\n")?;
    }

    let obj_ok = |kind: &str, name: &str, sql: &str, note: &str| TableResult {
        table: name.into(),
        status: "ok".into(),
        message: format!("Ditulis.{note}"),
        verdict: kind.into(),
        ddl: sql.into(),
        ..Default::default()
    };

    // Tipe enum/domain: dibutuhkan kolom tabel.
    if spec.structure {
        let types = objs::types_items(&mut src, &spec.db, PLACEHOLDER)?;
        if !types.is_empty() {
            out.w("--\n-- Tipe (enum/domain/composite/range)\n--\n")?;
            for it in &types {
                let sql = unqualify(&it.sql);
                out.stmt(&sql)?;
                rep.objects.push(obj_ok(it.kind, &it.name, &sql, ""));
            }
            out.w("\n")?;
        }
    }
    // Sequence mandiri (DEFAULT nextval(...) memakainya).
    if spec.structure {
        let seqs = objs::sequences_items(&mut src, &spec.db, PLACEHOLDER)?;
        if !seqs.is_empty() {
            out.w("--\n-- Sequence mandiri\n--\n")?;
            for it in &seqs {
                let sql = unqualify(&it.sql);
                out.stmt(&sql)?;
                rep.objects.push(obj_ok(it.kind, &it.name, &sql, ""));
            }
            out.w("\n")?;
        }
    }
    // Fungsi: yang tidak bergantung pada tipe baris tabel ditulis sebelum tabel (DEFAULT/CHECK/index bisa memakainya).
    let mut late_funcs = Vec::new();
    if spec.objects {
        let (funcs, refs) = objs::functions_items(&mut src, &spec.db, PLACEHOLDER)?;
        if !refs.is_empty() {
            rep.issues.push(Issue::new(
                "warn",
                "objek",
                "fungsi",
                tr!(
                    "Isi fungsi menyebut schema sumber \"{}\" dan ditulis apa adanya (gagal bila schema tujuan berbeda): {}.",
                    "Function body mentions the source schema \"{}\" and is written as is (it fails if the target schema differs): {}.",
                    spec.db,
                    refs.join(", ")
                ),
            ));
        }
        let (late, early): (Vec<_>, Vec<_>) = funcs.into_iter().partition(|f| f.late);
        if !early.is_empty() {
            out.w("--\n-- Fungsi & prosedur\n--\n")?;
            for it in &early {
                let sql = unqualify(&it.sql);
                out.stmt(&sql)?;
                rep.objects.push(obj_ok(it.kind, &it.name, &sql, &it.note));
            }
            out.w("\n")?;
        }
        late_funcs = late;
    }

    let total = list.len() as u64;
    let mut written_tables: Vec<String> = Vec::new();
    for (i, (t, est)) in list.iter().enumerate() {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
        }
        let label = format!("[{}/{}] {}", i + 1, total, t);
        progress(Progress { job: job.into(), stage: "tabel".into(), done: i as u64, total, message: label.clone() });
        let mut res = TableResult { table: t.clone(), status: "ok".into(), ..Default::default() };
        out.w(&format!("--\n-- Tabel {}\n--\n", qi(t)))?;
        let (design, notes) = clone_pg::copy_design(&mut src, &spec.db, t)?;
        let ex = clone_pg::extras(&mut src, &spec.db, t, PLACEHOLDER)?;
        let seqs = clone_pg::seq_infos(&mut src, &spec.db, t)?;
        let mut parts: Vec<String> = Vec::new();
        if spec.structure {
            let mut plan =
                designer_pg::plan_create_opts(PLACEHOLDER, &design, true).map_err(|e| tr!("Tabel \"{t}\": {e}", "Table \"{t}\": {e}"))?;
            // Tabel berpartisi: induk dengan PARTITION BY, lalu pohon partisinya (data ditulis dari induk).
            if let Some(key) = clone_pg::partition_key(&mut src, &spec.db, t)? {
                plan.statements[0].push_str(&format!(" PARTITION BY {key}"));
                let tree = clone_pg::partition_tree(&mut src, &spec.db, t, &|n| format!("\"{PLACEHOLDER}\".{}", qi(n)))?;
                res.message.push_str(&tr!("tabel berpartisi: {} partisi · ", "partitioned table: {} partitions · ", tree.len()));
                for (name, sql) in tree {
                    parts.push(name);
                    plan.statements.push(sql);
                }
            }
            let stmts: Vec<String> = plan.statements.iter().map(|s| unqualify(s)).collect();
            for st in &stmts {
                out.stmt(st)?;
            }
            res.ddl = stmts.join(";\n");
            let tq = format!("\"{PLACEHOLDER}\".{}", qi(t));
            for q in &seqs {
                out.stmt(&unqualify(&clone_pg::seq_options_sql(&tq, q)))?;
            }
        }
        if spec.data {
            let cols: Vec<(String, bool)> = design
                .columns
                .iter()
                .filter(|c| c.generated.is_empty())
                .map(|c| (c.name.clone(), clone_pg::is_numeric_type(&c.data_type)))
                .collect();
            let (rows, manifest) = export_table_data(&mut src, &mut out, &spec.db, t, &cols, *est, spec.verify, job, &label, progress)?;
            res.rows = rows;
            rep.rows += rows;
            res.message.push_str(&tr!("{rows} baris", "{rows} rows"));
            if let Some(m) = manifest {
                if m.rows != rows {
                    res.status = "peringatan".into();
                    res.message.push_str(&tr!(
                        " — jumlah baris berbeda dengan checksum ({}).",
                        " — row count differs from the checksum ({}).",
                        m.rows
                    ));
                } else {
                    res.message.push_str(" · checksum dicatat");
                }
                res.verdict = "CHECKSUM".into();
                out.w(&format!("{TAG_VERIFY}{}\n", serde_json::to_string(&m).map_err(|e| e.to_string())?))?;
            }
        } else {
            res.message.push_str("struktur saja");
        }
        if spec.structure {
            for (name, def) in &ex.constraints {
                out.stmt(&format!("ALTER TABLE {} ADD CONSTRAINT {} {def}", qi(t), qi(name)))?;
            }
            for (_, def) in &ex.indexes {
                out.stmt(&unqualify(def))?;
            }
            // Constraint/index yang hanya dimiliki satu partisi (bukan turunan induk).
            for child in &parts {
                let cex = clone_pg::extras(&mut src, &spec.db, child, PLACEHOLDER)?;
                for (name, def) in &cex.constraints {
                    out.stmt(&format!("ALTER TABLE {} ADD CONSTRAINT {} {def}", qi(child), qi(name)))?;
                }
                for (_, def) in &cex.indexes {
                    out.stmt(&unqualify(def))?;
                }
            }
        }
        // Posisi sequence: tidak lebih rendah dari sumber dan dari max(kolom)+1 (INSERT tanpa id tidak bentrok).
        for q in seqs.iter().filter(|q| q.incr > 0) {
            let want = q.last.and_then(|l| l.checked_add(q.incr)).unwrap_or(q.start);
            let col = qi(&q.col);
            out.stmt(&format!(
                "SELECT setval(pg_get_serial_sequence({}, {}), GREATEST({want}, COALESCE((SELECT max({col}) + 1 FROM {}), {want})), false)",
                ql(&qi(t)),
                ql(&q.col),
                qi(t)
            ))?;
        }
        if !notes.trim().is_empty() && spec.structure {
            res.message.push_str(&format!(" · {}", notes.trim()));
        }
        out.w("\n")?;
        written_tables.push(t.clone());
        rep.tables.push(res);
    }

    // Foreign key: setelah semua data, server memvalidasi seluruh baris.
    let fks: Vec<_> = clone_pg::foreign_keys(&mut src, &spec.db)?.into_iter().filter(|(t, _, _)| written_tables.contains(t)).collect();
    if spec.structure && !fks.is_empty() {
        out.w("--\n-- Foreign key (dipasang setelah semua data: server memvalidasi seluruh baris)\n--\n")?;
        for (t, name, def) in &fks {
            out.stmt(&format!("ALTER TABLE {} ADD CONSTRAINT {} {def}", qi(t), qi(name)))?;
        }
        rep.foreign_keys = fks.len() as u64;
        out.w("\n")?;
    }

    if spec.objects {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
        }
        progress(Progress { job: job.into(), stage: "objek".into(), done: total, total, message: "Objek program…".into() });
        if !late_funcs.is_empty() {
            out.w("--\n-- Fungsi yang memakai tipe baris tabel\n--\n")?;
            for it in &late_funcs {
                let sql = unqualify(&it.sql);
                out.stmt(&sql)?;
                rep.objects.push(obj_ok(it.kind, &it.name, &sql, &it.note));
            }
            out.w("\n")?;
        }
        let views = src
            .query(
                "SELECT c.relname::text, c.relkind::text, pg_get_viewdef(c.oid, true) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relkind IN ('v', 'm') ORDER BY c.oid",
                &[&spec.db],
            )
            .map_err(pg::pg_err)?;
        let deps: Vec<(String, String)> = src
            .query(
                "SELECT DISTINCT dep.relname::text, ref.relname::text FROM pg_depend d \
                 JOIN pg_rewrite r ON r.oid = d.objid JOIN pg_class dep ON dep.oid = r.ev_class JOIN pg_class ref ON ref.oid = d.refobjid \
                 JOIN pg_namespace n1 ON n1.oid = dep.relnamespace JOIN pg_namespace n2 ON n2.oid = ref.relnamespace \
                 WHERE d.classid = 'pg_rewrite'::regclass AND d.refclassid = 'pg_class'::regclass AND dep.oid <> ref.oid \
                   AND dep.relkind IN ('v', 'm') AND ref.relkind IN ('v', 'm') AND n1.nspname = $1 AND n2.nspname = $1",
                &[&spec.db],
            )
            .map_err(pg::pg_err)?
            .into_iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
        let names: Vec<String> = views.iter().map(|r| r.get::<_, String>(0)).collect();
        let mut view_names = Vec::new();
        if !views.is_empty() {
            out.w("--\n-- View & materialized view (urut dependensi)\n--\n")?;
        }
        for i in order_by_deps(&names, &deps) {
            let (name, kind, def): (String, String, Option<String>) = (views[i].get(0), views[i].get(1), views[i].get(2));
            let def = def.unwrap_or_default().trim_end().trim_end_matches(';').to_string();
            let (kw, label, tail) =
                if kind == "m" { ("MATERIALIZED VIEW", "MATERIALIZED VIEW", " WITH DATA") } else { ("VIEW", "VIEW", "") };
            let sql = format!("CREATE {kw} {} AS\n{def}{tail}", qi(&name));
            out.stmt(&sql)?;
            rep.objects.push(obj_ok(label, &name, &sql, ""));
            view_names.push(name);
        }
        if !views.is_empty() {
            out.w("\n")?;
        }
        // Trigger paling akhir: tidak menyala saat data dimuat.
        let mut allowed = written_tables.clone();
        allowed.extend(view_names.iter().cloned());
        let trigs = objs::triggers_items(&mut src, &spec.db, PLACEHOLDER, Some(&allowed))?;
        if !trigs.is_empty() {
            out.w("--\n-- Trigger (dipasang setelah data: tidak menyala saat import)\n--\n")?;
            for it in &trigs {
                let sql = unqualify(&it.sql);
                out.stmt(&sql)?;
                rep.objects.push(obj_ok(it.kind, &it.name, &sql, ""));
            }
            out.w("\n")?;
        }
        // Komentar objek (tabel/kolom sudah ada di CREATE TABLE lewat Designer): hanya untuk objek yang ikut tertulis.
        let mut have = written_tables.clone();
        have.extend(view_names.iter().cloned());
        let comments: Vec<_> = objs::comment_items(&mut src, &spec.db, PLACEHOLDER)?
            .into_iter()
            .filter(|c| c.what != "SCHEMA" && c.rel.as_ref().is_none_or(|r| have.contains(r)))
            .collect();
        if !comments.is_empty() {
            out.w("--\n-- Komentar objek\n--\n")?;
            for c in &comments {
                let sql = unqualify(&c.sql);
                out.stmt(&sql)?;
            }
            out.w("\n")?;
            rep.objects.push(obj_ok("COMMENT", "Komentar objek", "", &format!("{} komentar", comments.len())));
        }
        // Hak akses: dibungkus DO agar hanya berlaku bila role-nya ada di server tujuan (import tidak gagal karena role).
        let grants: Vec<_> =
            objs::grant_items(&mut src, &spec.db, PLACEHOLDER)?.into_iter().filter(|g| !g.sql.contains(" ON SCHEMA ")).collect();
        if !grants.is_empty() {
            out.w("--\n-- Hak akses (hanya untuk role yang ada di server tujuan)\n--\n")?;
            for g in &grants {
                let sql = unqualify(&g.sql);
                let stmt = guarded(g.role.as_deref(), &sql, false);
                out.stmt(&stmt)?;
                rep.objects.push(obj_ok("GRANT", &g.what, &sql, ""));
            }
            out.w("\n")?;
        }
    }
    if spec.owners {
        let owners: Vec<_> =
            objs::owner_items(&mut src, &spec.db, PLACEHOLDER)?.into_iter().filter(|g| !g.sql.starts_with("ALTER SCHEMA")).collect();
        if !owners.is_empty() {
            out.w("--\n-- Owner (hanya untuk role yang ada di server tujuan dan bila wewenang cukup)\n--\n")?;
            for g in &owners {
                let sql = unqualify(&g.sql);
                let stmt = guarded(g.role.as_deref(), &sql, true);
                out.stmt(&stmt)?;
                rep.objects.push(obj_ok("OWNER", &g.what, &sql, ""));
            }
            out.w("\n")?;
        }
    }
    if spec.large_objects {
        let los = objs::large_objects(&mut src)?;
        out.w(&format!("--\n-- Large object ({}; OID dipertahankan, dilewati bila OID sudah ada)\n--\n", los.len()))?;
        let mut bytes = 0usize;
        for lo in &los {
            let data = objs::large_object_bytes(&mut src, lo.oid)?;
            bytes += data.len();
            let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
            out.stmt(&format!(
                "DO $ads$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_largeobject_metadata WHERE oid = {0}) THEN PERFORM lo_from_bytea({0}, '\\x{hex}'::bytea); END IF; END $ads$",
                lo.oid
            ))?;
            if spec.owners {
                out.stmt(&guarded(Some(&lo.owner), &format!("ALTER LARGE OBJECT {} OWNER TO {}", lo.oid, qi(&lo.owner)), true))?;
            }
            for (role, privs, grantable) in &lo.acl {
                let to = role.as_ref().map(|r| qi(r)).unwrap_or_else(|| "PUBLIC".into());
                let sql = format!("GRANT {privs} ON LARGE OBJECT {} TO {to}{}", lo.oid, if *grantable { " WITH GRANT OPTION" } else { "" });
                out.stmt(&guarded(role.as_deref(), &sql, false))?;
            }
        }
        out.w("\n")?;
        rep.objects.push(obj_ok("LARGE OBJECT", &format!("{} objek", los.len()), "", &format!("{bytes} byte")));
    }

    let _ = src.batch_execute("COMMIT");
    out.w(&format!("-- Selesai: {} tabel, {} baris.\n", rep.tables.len(), rep.rows))?;
    rep.statements = out.statements;
    out.finish()?;
    progress(Progress { job: job.into(), stage: "selesai".into(), done: total, total, message: "Selesai".into() });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn export_table_data(
    src: &mut Client,
    out: &mut Sink,
    schema: &str,
    table: &str,
    cols: &[(String, bool)],
    estimate: u64,
    verify: bool,
    job: &str,
    label: &str,
    progress: &dyn Fn(Progress),
) -> Result<(u64, Option<Manifest>), String> {
    if cols.is_empty() {
        return Ok((0, None));
    }
    let col_list = cols.iter().map(|(c, _)| qi(c)).collect::<Vec<_>>().join(",");
    let sel = cols.iter().map(|(c, _)| format!("{}::text", qi(c))).collect::<Vec<_>>().join(", ");
    let head = format!("INSERT INTO {} ({col_list}) VALUES\n", qi(table));
    src.batch_execute(&format!("DECLARE __ads_dump NO SCROLL CURSOR FOR SELECT {sel} FROM {}.{}", qi(schema), qi(table)))
        .map_err(pg::pg_err)?;
    let mut n: u64 = 0;
    let mut stmt = String::new();
    let mut tuple = String::new();
    let mut last = Instant::now();
    loop {
        let rows = src.query("FETCH 2000 FROM __ads_dump", &[]).map_err(pg::pg_err)?;
        if rows.is_empty() {
            break;
        }
        for row in &rows {
            tuple.clear();
            tuple.push('(');
            for (i, (_, numeric)) in cols.iter().enumerate() {
                if i > 0 {
                    tuple.push(',');
                }
                let v: Option<String> = row.get(i);
                tuple.push_str(&literal(v.as_deref(), *numeric));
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
        }
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
        }
        if last.elapsed().as_millis() > 200 {
            last = Instant::now();
            progress(Progress {
                job: job.into(),
                stage: "data".into(),
                done: n,
                total: estimate.max(n),
                message: tr!("{label} — {n} baris", "{label} — {n} rows"),
            });
        }
    }
    src.batch_execute("CLOSE __ads_dump").map_err(pg::pg_err)?;
    if !stmt.is_empty() {
        out.stmt(&stmt)?;
    }
    if !verify {
        return Ok((n, None));
    }
    let names: Vec<String> = cols.iter().map(|(c, _)| c.clone()).collect();
    Ok((n, Some(table_checksum(src, schema, table, &names)?)))
}

// --------------------------------------------------------------------------
// Pembaca statement (streaming)
// --------------------------------------------------------------------------

pub(crate) enum Piece {
    Stmt(u64, String),
    /// `COPY … FROM stdin;` — barisnya dibaca dengan `read_copy`.
    Copy(u64, String),
}

#[derive(Clone, PartialEq)]
enum St {
    Normal,
    Single { esc: bool },
    Double,
    Dollar(Vec<char>),
    Block(u32),
}

fn ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Memecah isi file SQL PostgreSQL menjadi statement tanpa memuat seluruh file ke memori.
pub(crate) struct PgReader<R: BufRead> {
    r: R,
    line_no: u64,
    cur: String,
    cur_line: u64,
    started: bool,
    state: St,
    depth: i32,
    word: String,
    prev_word: String,
    atomic_body: bool,
    case_depth: i32,
    pending: VecDeque<Piece>,
    eof: bool,
    copy_pending: bool,
    pub header: Option<serde_json::Value>,
    pub manifest: Vec<Manifest>,
}

impl<R: BufRead> PgReader<R> {
    pub fn new(r: R) -> Self {
        PgReader {
            r,
            line_no: 0,
            cur: String::new(),
            cur_line: 0,
            started: false,
            state: St::Normal,
            depth: 0,
            word: String::new(),
            prev_word: String::new(),
            atomic_body: false,
            case_depth: 0,
            pending: VecDeque::new(),
            eof: false,
            copy_pending: false,
            header: None,
            manifest: Vec::new(),
        }
    }

    fn end_word(&mut self) {
        if self.word.is_empty() {
            return;
        }
        let w = self.word.to_uppercase();
        if w == "ATOMIC" && self.prev_word == "BEGIN" {
            self.atomic_body = true;
            self.case_depth = 0;
        } else if self.atomic_body {
            if w == "CASE" {
                self.case_depth += 1;
            } else if w == "END" {
                if self.case_depth > 0 {
                    self.case_depth -= 1;
                } else {
                    self.atomic_body = false;
                }
            }
        }
        self.prev_word = w;
        self.word.clear();
    }

    fn push(&mut self, c: char) {
        if !self.started && !c.is_whitespace() {
            self.started = true;
            self.cur_line = self.line_no;
        }
        self.cur.push(c);
    }

    fn flush(&mut self) {
        self.end_word();
        let s = self.cur.trim().to_string();
        if !s.is_empty() {
            let up: String = s.chars().take(300).collect::<String>().to_uppercase();
            if up.starts_with("COPY ") && up.contains("FROM STDIN") {
                self.pending.push_back(Piece::Copy(self.cur_line, s));
                self.copy_pending = true;
            } else {
                self.pending.push_back(Piece::Stmt(self.cur_line, s));
            }
        }
        self.cur.clear();
        self.started = false;
        self.depth = 0;
        self.prev_word.clear();
        self.atomic_body = false;
        self.case_depth = 0;
    }

    fn feed_line(&mut self, line: &str) {
        if self.state == St::Normal && !self.started {
            if line.trim_start().starts_with('\\') {
                return; // perintah meta psql (\connect, \restrict, …)
            }
            if let Some(rest) = line.strip_prefix(TAG_DUMP) {
                if let Ok(v) = serde_json::from_str(rest.trim()) {
                    self.header = Some(v);
                }
                return;
            }
            if let Some(rest) = line.strip_prefix(TAG_VERIFY) {
                if let Ok(m) = serde_json::from_str::<Manifest>(rest.trim()) {
                    self.manifest.push(m);
                }
                return;
            }
        }
        let ch: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < ch.len() {
            let c = ch[i];
            let next = ch.get(i + 1).copied();
            match self.state.clone() {
                St::Normal => {
                    if ident_char(c) {
                        self.word.push(c);
                        self.push(c);
                        i += 1;
                        continue;
                    }
                    self.end_word();
                    if c == '-' && next == Some('-') {
                        if self.started {
                            self.cur.push('\n');
                        }
                        return; // komentar baris: sisa baris dibuang
                    }
                    if c == '/' && next == Some('*') {
                        self.state = St::Block(1);
                        if self.started {
                            self.cur.push(' ');
                        }
                        i += 2;
                        continue;
                    }
                    if c == '\'' {
                        // E'...' memakai escape backslash; awalan E harus berdiri sendiri (bukan akhir identifier).
                        let esc = i >= 1 && matches!(ch[i - 1], 'e' | 'E') && (i < 2 || !ident_char(ch[i - 2]));
                        self.state = St::Single { esc };
                        self.push(c);
                        i += 1;
                        continue;
                    }
                    if c == '"' {
                        self.state = St::Double;
                        self.push(c);
                        i += 1;
                        continue;
                    }
                    if c == '$' && (i == 0 || !ident_char(ch[i - 1])) {
                        // $tag$ … $tag$ (tag tidak boleh diawali angka; `$1` bukan dollar-quote)
                        let mut j = i + 1;
                        while j < ch.len() && ident_char(ch[j]) {
                            j += 1;
                        }
                        let tag_ok = j < ch.len() && ch[j] == '$' && (j == i + 1 || !ch[i + 1].is_ascii_digit());
                        if tag_ok {
                            let tag: Vec<char> = ch[i..=j].to_vec();
                            for &t in &tag {
                                self.push(t);
                            }
                            self.state = St::Dollar(tag);
                            i = j + 1;
                            continue;
                        }
                    }
                    if c == '(' {
                        self.depth += 1;
                    } else if c == ')' {
                        self.depth = (self.depth - 1).max(0);
                    } else if c == ';' && self.depth == 0 && !self.atomic_body {
                        self.flush();
                        if self.copy_pending {
                            return; // data COPY dimulai di baris berikutnya
                        }
                        i += 1;
                        continue;
                    }
                    self.push(c);
                    i += 1;
                }
                St::Single { esc } => {
                    self.push(c);
                    if esc && c == '\\' {
                        if let Some(n) = next {
                            self.push(n);
                            i += 2;
                            continue;
                        }
                    } else if c == '\'' {
                        if next == Some('\'') {
                            self.push('\'');
                            i += 2;
                            continue;
                        }
                        self.state = St::Normal;
                    }
                    i += 1;
                }
                St::Double => {
                    self.push(c);
                    if c == '"' {
                        if next == Some('"') {
                            self.push('"');
                            i += 2;
                            continue;
                        }
                        self.state = St::Normal;
                    }
                    i += 1;
                }
                St::Dollar(tag) => {
                    if c == '$' && ch[i..].starts_with(&tag) {
                        for &t in &tag {
                            self.push(t);
                        }
                        i += tag.len();
                        self.state = St::Normal;
                    } else {
                        self.push(c);
                        i += 1;
                    }
                }
                St::Block(d) => {
                    if c == '/' && next == Some('*') {
                        self.state = St::Block(d + 1);
                        i += 2;
                    } else if c == '*' && next == Some('/') {
                        self.state = if d <= 1 { St::Normal } else { St::Block(d - 1) };
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
        }
        self.end_word();
    }

    fn read_line(&mut self) -> Result<Option<String>, String> {
        let mut buf = String::new();
        match self.r.read_line(&mut buf) {
            Ok(0) => Ok(None),
            Ok(_) => {
                self.line_no += 1;
                Ok(Some(buf))
            }
            Err(e) => {
                let hint = if e.kind() == std::io::ErrorKind::InvalidData {
                    tr!(" File harus berenkode UTF-8.", " The file must be UTF-8 encoded.")
                } else {
                    String::new()
                };
                Err(tr!(
                    "Gagal membaca file di sekitar baris {}: {e}.{hint}",
                    "Failed to read the file around line {}: {e}.{hint}",
                    self.line_no + 1
                ))
            }
        }
    }

    /// Statement berikutnya; `None` di akhir file.
    pub fn next_piece(&mut self) -> Option<Result<Piece, String>> {
        if self.copy_pending {
            // Pemanggil tidak membaca data COPY (mis. pratinjau): lewati sampai `\.`.
            if let Err(e) = self.read_copy(&mut |_| Ok(())) {
                self.eof = true;
                return Some(Err(e));
            }
        }
        loop {
            if let Some(p) = self.pending.pop_front() {
                return Some(Ok(p));
            }
            if self.eof {
                return None;
            }
            match self.read_line() {
                Ok(Some(l)) => self.feed_line(&l),
                Ok(None) => {
                    self.eof = true;
                    if self.started {
                        self.flush();
                    }
                }
                Err(e) => {
                    self.eof = true;
                    return Some(Err(e));
                }
            }
        }
    }

    /// Baca baris data setelah `COPY … FROM stdin;` sampai baris `\.`; tiap baris (dengan newline) diteruskan ke `sink`.
    pub fn read_copy(&mut self, sink: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
        self.copy_pending = false;
        while let Some(l) = self.read_line()? {
            if l.trim_end_matches(['\r', '\n']) == "\\." {
                return Ok(());
            }
            sink(l.as_bytes())?;
        }
        Ok(())
    }
}

type Opened = (PgReader<Box<dyn BufRead>>, Rc<Cell<u64>>, u64, bool);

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
    Ok((PgReader::new(r), n, size, gz))
}

// --------------------------------------------------------------------------
// Klasifikasi statement
// --------------------------------------------------------------------------

fn head_words(stmt: &str, n: usize) -> Vec<String> {
    query::strip_leading_comments(stmt)
        .split(|c: char| c.is_whitespace() || c == '(' || c == ';')
        .filter(|w| !w.is_empty())
        .take(n)
        .map(|w| w.to_uppercase())
        .collect()
}

/// Bungkus perintah dalam blok DO: hanya jalan bila role ada di tujuan (None = selalu); `swallow` menelan error kurang wewenang.
fn guarded(role: Option<&str>, sql: &str, swallow: bool) -> String {
    let body = format!("EXECUTE {}", quote_literal(sql));
    let body = match role {
        Some(r) => format!("IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = {}) THEN {body}; END IF;", quote_literal(r)),
        None => format!("{body};"),
    };
    let exc = if swallow { " EXCEPTION WHEN insufficient_privilege THEN NULL;" } else { "" };
    format!("DO $ads$ BEGIN {body}{exc} END $ads$")
}

fn quote_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Statement yang dilewati saat import (mengarah ke objek di luar schema tujuan, atau di luar cakupan).
fn skip_reason(stmt: &str) -> Option<String> {
    let w = head_words(stmt, 2);
    let a = w.first().map(String::as_str).unwrap_or("");
    let b = w.get(1).map(String::as_str).unwrap_or("");
    match (a, b) {
        ("CREATE" | "DROP" | "ALTER", "DATABASE") => {
            Some(tr!("perintah tingkat database — tujuan dipilih di aplikasi", "database-level command — the target is chosen in the app"))
        }
        ("BEGIN" | "COMMIT" | "END" | "ROLLBACK" | "START", _) => {
            Some(tr!("perintah transaksi — transaksi diatur aplikasi", "transaction command — the app manages transactions"))
        }
        ("GRANT" | "REVOKE", _) => Some(tr!("hak akses tidak diimpor", "privileges are not imported")),
        ("ALTER", "DEFAULT") => Some(tr!("hak akses bawaan tidak diimpor", "default privileges are not imported")),
        ("SET", "ROLE" | "SESSION") => {
            Some(tr!("pergantian role tidak diizinkan saat import", "switching roles is not allowed during import"))
        }
        ("ALTER", _) if stmt.to_uppercase().contains(" OWNER TO ") => Some(tr!(
            "owner tidak diimpor — objek dimiliki user yang meng-import",
            "owner is not imported — objects are owned by the importing user"
        )),
        _ => None,
    }
}

fn is_data_stmt(stmt: &str) -> bool {
    matches!(head_words(stmt, 1).first().map(String::as_str), Some("INSERT" | "UPDATE" | "DELETE" | "COPY"))
}

fn is_set_stmt(stmt: &str) -> bool {
    head_words(stmt, 1).first().map(String::as_str) == Some("SET")
}

fn risk(stmt: &str) -> Option<String> {
    query::classify(query::strip_leading_comments(stmt)).risk
}

/// Bagian-bagian identifier `a."b c".d` di awal `s` (berhenti di spasi/kurung/titik koma).
fn ident_parts(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                while let Some(d) = chars.next() {
                    if d == '"' {
                        if chars.peek() == Some(&'"') {
                            cur.push('"');
                            chars.next();
                        } else {
                            break;
                        }
                    } else {
                        cur.push(d);
                    }
                }
            }
            '.' => parts.push(std::mem::take(&mut cur)),
            c if c.is_whitespace() || c == '(' || c == ';' => break,
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

/// Nama tabel pada `CREATE [UNLOGGED|TEMP] TABLE [IF NOT EXISTS] [schema.]nama`.
fn create_table_name(stmt: &str) -> Option<String> {
    let s = query::strip_leading_comments(stmt);
    let up = s.to_uppercase();
    let mut rest = up.strip_prefix("CREATE")?.trim_start();
    for w in ["GLOBAL", "LOCAL", "UNLOGGED", "TEMPORARY", "TEMP"] {
        rest = rest.strip_prefix(w).map(str::trim_start).unwrap_or(rest);
    }
    rest = rest.strip_prefix("TABLE")?.trim_start();
    rest = rest.strip_prefix("IF NOT EXISTS").map(str::trim_start).unwrap_or(rest);
    let orig = &s[s.len() - rest.len()..];
    ident_parts(orig).pop()
}

// --------------------------------------------------------------------------
// Pratinjau & import
// --------------------------------------------------------------------------

pub(crate) fn import_preview(spec: &ImportSpec, c: &ConnConfig, path: &Path) -> Result<ImportPreview, String> {
    if spec.db.trim().is_empty() {
        return Err(tr!("Isi nama schema tujuan.", "Enter the target schema name."));
    }
    let (mut rd, _, size, gz) = open_sql(path)?;
    let mut p = ImportPreview { path: spec.path.clone(), bytes: size, compressed: gz, ..Default::default() };
    let mut created: Vec<String> = Vec::new();
    while let Some(item) = rd.next_piece() {
        let (line, stmt, copy) = match item? {
            Piece::Stmt(l, s) => (l, s, false),
            Piece::Copy(l, s) => (l, s, true),
        };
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
        } else if copy || is_data_stmt(&stmt) {
            p.inserts += 1;
        }
    }
    p.header = rd.header.take();
    p.verify_tables = rd.manifest.len() as u64;
    let mut cl = pg::connect(c)?;
    p.target_exists = cl.query_opt("SELECT 1 FROM pg_namespace WHERE nspname = $1", &[&spec.db]).map_err(pg::pg_err)?.is_some();
    if p.target_exists {
        let existing: HashSet<String> = pg::tables(&mut cl, &spec.db)?.into_iter().map(|t| t.name.to_lowercase()).collect();
        p.target_tables = existing.len() as u64;
        p.conflicts = created.into_iter().filter(|t| existing.contains(&t.to_lowercase())).collect();
    }
    Ok(p)
}

/// Jalankan satu statement lewat protokol sederhana; mengembalikan jumlah baris terpengaruh.
fn run_stmt(cl: &mut Client, sql: &str) -> Result<u64, postgres::Error> {
    let mut n = 0;
    for m in cl.simple_query(sql)? {
        if let SimpleQueryMessage::CommandComplete(k) = m {
            n += k;
        }
    }
    Ok(n)
}

fn sqlstate(e: &postgres::Error) -> String {
    e.code().map(|c| c.code().to_string()).unwrap_or_default()
}

/// Kegagalan karena objek yang dirujuk belum ada: dicoba lagi di akhir (undefined_table / function / object).
fn is_dependency_error(code: &str) -> bool {
    matches!(code, "42P01" | "42883" | "42704")
}

pub(crate) fn import_inner(
    spec: &ImportSpec,
    c: &ConnConfig,
    path: &Path,
    job: &str,
    progress: &dyn Fn(Progress),
    rep: &mut DumpReport,
) -> Result<(), String> {
    let mut cl = pg::connect(c)?;
    let atomic = spec.stop_on_error;
    let (mut rd, read_bytes, size, gz) = open_sql(path)?;
    rep.bytes = size;
    rep.compressed = gz;

    if atomic {
        cl.batch_execute("BEGIN").map_err(pg::pg_err)?;
    }
    let exists = cl.query_opt("SELECT 1 FROM pg_namespace WHERE nspname = $1", &[&spec.db]).map_err(pg::pg_err)?.is_some();
    if !exists {
        if !spec.create_db {
            let _ = cl.batch_execute("ROLLBACK");
            return Err(tr!(
                "Schema \"{}\" belum ada. Centang \"buat schema bila belum ada\".",
                "Schema \"{}\" does not exist. Tick \"create schema if missing\".",
                spec.db
            ));
        }
        let sql = designer_pg::create_schema_sql(&spec.db).inspect_err(|_| {
            let _ = cl.batch_execute("ROLLBACK");
        })?;
        cl.batch_execute(&sql).map_err(pg::pg_err)?;
    }
    cl.batch_execute(&format!("SET search_path = {}, public", qi(&spec.db))).map_err(pg::pg_err)?;

    let rollback = |cl: &mut Client| {
        if atomic {
            let _ = cl.batch_execute("ROLLBACK");
        }
    };
    let mut last = Instant::now();
    let mut n_stmt: u64 = 0;
    let mut stopped = false;
    let mut deferred: Vec<(u64, String, String)> = Vec::new();
    let report_progress = |n: u64, rows: u64| {
        progress(Progress {
            job: job.into(),
            stage: "bytes".into(),
            done: read_bytes.get().min(size),
            total: size,
            message: tr!("{n} statement · {rows} baris dimuat", "{n} statements · {rows} rows loaded"),
        })
    };

    while let Some(item) = rd.next_piece() {
        let (line, stmt, copy) = match item {
            Ok(Piece::Stmt(l, s)) => (l, s, false),
            Ok(Piece::Copy(l, s)) => (l, s, true),
            Err(e) => {
                rollback(&mut cl);
                return Err(e);
            }
        };
        n_stmt += 1;
        if transfer::CANCEL.load(Ordering::SeqCst) {
            rollback(&mut cl);
            return Err(if atomic {
                tr!(
                    "Dibatalkan oleh pengguna. Transaksi di-rollback: tidak ada perubahan.",
                    "Cancelled by the user. The transaction was rolled back: nothing changed."
                )
            } else {
                tr!(
                    "Dibatalkan oleh pengguna. Statement yang sudah dijalankan TIDAK dibatalkan (import tidak atomik).",
                    "Cancelled by the user. Statements already run were NOT undone (the import is not atomic)."
                )
            });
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
            if copy {
                let _ = rd.read_copy(&mut |_| Ok(()));
            }
            continue;
        }
        if let Some(r) = risk(&stmt) {
            if !spec.confirm_destructive {
                rollback(&mut cl);
                return Err(tr!(
                    "Statement berisiko di baris {line} belum dikonfirmasi ({r}). Jalankan pratinjau lalu konfirmasi.{}",
                    "Risky statement at line {line} is not confirmed ({r}). Run the preview, then confirm.{}",
                    if atomic {
                        tr!(" Tidak ada yang dijalankan (transaksi di-rollback).", " Nothing was run (the transaction was rolled back).")
                    } else {
                        tr!(" Statement sebelumnya sudah dijalankan.", " Earlier statements have already run.")
                    }
                ));
            }
        }

        if copy {
            let res: Result<u64, String> = (|| {
                let mut w = cl.copy_in(stmt.as_str()).map_err(pg::pg_err)?;
                rd.read_copy(&mut |b| w.write_all(b).map_err(|e| e.to_string()))?;
                w.finish().map_err(pg::pg_err)
            })();
            match res {
                Ok(k) => {
                    rep.statements += 1;
                    rep.rows += k;
                }
                Err(msg) => {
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
            continue;
        }

        let data = is_data_stmt(&stmt);
        let set = is_set_stmt(&stmt);
        let create = head_words(&stmt, 1).first().map(String::as_str) == Some("CREATE");
        // Dalam transaksi, statement yang boleh gagal (SET, CREATE yang menunggu dependensi) dibungkus SAVEPOINT.
        let sp = atomic && (set || create);
        if sp {
            cl.batch_execute("SAVEPOINT ads_stmt").map_err(pg::pg_err)?;
        }
        match run_stmt(&mut cl, &stmt) {
            Ok(aff) => {
                if sp {
                    cl.batch_execute("RELEASE SAVEPOINT ads_stmt").map_err(pg::pg_err)?;
                }
                rep.statements += 1;
                if data {
                    rep.rows += aff;
                }
            }
            Err(e) => {
                if sp {
                    cl.batch_execute("ROLLBACK TO SAVEPOINT ads_stmt").map_err(pg::pg_err)?;
                }
                let code = sqlstate(&e);
                let msg = pg::pg_err(e);
                if set {
                    rep.issues.push(Issue::new("warn", "SET", &tr!("baris {line}", "line {line}"), format!("{} — {msg}", snippet(&stmt))));
                    continue;
                }
                if create && is_dependency_error(&code) {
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

    // Ulangi CREATE yang menunggu dependensi sampai tidak ada kemajuan.
    if !stopped {
        for _ in 0..8 {
            if deferred.is_empty() {
                break;
            }
            let before = deferred.len();
            let mut next = Vec::new();
            for (line, stmt, msg) in deferred {
                if atomic {
                    cl.batch_execute("SAVEPOINT ads_stmt").map_err(pg::pg_err)?;
                }
                match run_stmt(&mut cl, &stmt) {
                    Ok(_) => {
                        if atomic {
                            cl.batch_execute("RELEASE SAVEPOINT ads_stmt").map_err(pg::pg_err)?;
                        }
                        rep.statements += 1;
                    }
                    Err(e) => {
                        if atomic {
                            cl.batch_execute("ROLLBACK TO SAVEPOINT ads_stmt").map_err(pg::pg_err)?;
                        }
                        next.push((line, stmt, if sqlstate(&e).is_empty() { msg } else { pg::pg_err(e) }));
                    }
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
    report_progress(n_stmt, rep.rows);

    if atomic {
        if stopped || rep.failed > 0 {
            let _ = cl.batch_execute("ROLLBACK");
            rep.issues.push(Issue::new(
                "error",
                "import",
                &spec.db,
                tr!(
                    "Import gagal dan SELURUH perubahan dibatalkan (transaksi di-rollback) — schema tujuan tidak berubah. \
                 Perbaiki penyebabnya lalu import ulang.",
                    "The import failed and ALL changes were undone (transaction rolled back) — the target schema is unchanged. \
                 Fix the cause, then import again."
                ),
            ));
            rep.statements = 0;
            rep.rows = 0;
            return Ok(());
        }
        cl.batch_execute("COMMIT").map_err(|e| format!("COMMIT gagal: {}", pg::pg_err(e)))?;
    } else if stopped {
        rep.issues.push(Issue::new(
            "error",
            "import",
            &spec.db,
            tr!("Import berhenti di error pertama.", "The import stopped at the first error."),
        ));
    }

    // Verifikasi dengan catatan checksum dari file export (pengaturan sesi sama dengan saat export).
    let manifest = std::mem::take(&mut rd.manifest);
    let total = manifest.len() as u64;
    if !manifest.is_empty() {
        for s in SESSION_HEADER {
            let _ = cl.batch_execute(s);
        }
    }
    for (i, m) in manifest.iter().enumerate() {
        progress(Progress {
            job: job.into(),
            stage: "verifikasi".into(),
            done: i as u64,
            total,
            message: tr!("Verifikasi [{}/{}] {}", "Verifying [{}/{}] {}", i + 1, total, m.table),
        });
        rep.tables.push(verify_table(&mut cl, &spec.db, m));
    }
    progress(Progress { job: job.into(), stage: "selesai".into(), done: total, total, message: "Selesai".into() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(s: &str) -> Vec<String> {
        let mut rd = PgReader::new(std::io::Cursor::new(s.as_bytes().to_vec()));
        let mut v = Vec::new();
        while let Some(p) = rd.next_piece() {
            match p.unwrap() {
                Piece::Stmt(_, t) => v.push(t),
                Piece::Copy(_, t) => {
                    let mut data = String::new();
                    rd.read_copy(&mut |b| {
                        data.push_str(std::str::from_utf8(b).unwrap());
                        Ok(())
                    })
                    .unwrap();
                    v.push(format!("{t} <<{data}>>"));
                }
            }
        }
        v
    }

    #[test]
    fn splits_basic_and_quotes() {
        let v = pieces("SELECT 1; SELECT 'a;b''c';\nSELECT \"x;y\"; -- komentar; tidak dipecah\nSELECT 3");
        assert_eq!(v, vec!["SELECT 1", "SELECT 'a;b''c'", "SELECT \"x;y\"", "SELECT 3"]);
    }

    #[test]
    fn handles_dollar_quotes_escape_strings_and_comments() {
        let f = "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $body$ BEGIN RETURN 1; END $body$;\n\
                 SELECT E'it\\'s; ok';\nSELECT $$a;b$$, $1;\n/* blok /* bersarang */ ; masih komentar */ SELECT 2;\nSELECT 'x\\';";
        let v = pieces(f);
        assert_eq!(v.len(), 5, "{v:?}");
        assert!(v[0].contains("RETURN 1; END"));
        assert_eq!(v[1], "SELECT E'it\\'s; ok'");
        assert_eq!(v[2], "SELECT $$a;b$$, $1");
        assert_eq!(v[3], "SELECT 2");
        // string biasa: backslash bukan escape
        assert_eq!(v[4], "SELECT 'x\\'");
    }

    #[test]
    fn keeps_semicolons_inside_parens_and_begin_atomic() {
        let v = pieces(
            "CREATE RULE r AS ON INSERT TO t DO ALSO (INSERT INTO a VALUES (1); INSERT INTO b VALUES (2));\n\
             CREATE FUNCTION g() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT CASE WHEN true THEN 1 END; SELECT 2; END;\nSELECT 9;",
        );
        assert_eq!(v.len(), 3, "{v:?}");
        assert!(v[0].contains("INSERT INTO b"));
        assert!(v[1].ends_with("END"));
        assert_eq!(v[2], "SELECT 9");
    }

    #[test]
    fn reads_copy_blocks_and_meta_commands() {
        let v = pieces("\\connect x\nSET a = 1;\nCOPY public.t (id, v) FROM stdin;\n1\tsatu\n2\t\\N\n\\.\n\nSELECT 5;\n");
        assert_eq!(v.len(), 3, "{v:?}");
        assert_eq!(v[1], "COPY public.t (id, v) FROM stdin <<1\tsatu\n2\t\\N\n>>");
        assert_eq!(v[2], "SELECT 5");
    }

    #[test]
    fn skipped_copy_data_is_not_parsed_as_sql() {
        let mut rd = PgReader::new(std::io::Cursor::new(b"COPY t FROM stdin;\nDROP TABLE x;\n\\.\nSELECT 1;\n".to_vec()));
        let mut n = 0;
        while let Some(p) = rd.next_piece() {
            let _ = p.unwrap();
            n += 1;
        }
        assert_eq!(n, 2);
    }

    #[test]
    fn collects_header_and_manifest() {
        let m = Manifest {
            table: "t".into(),
            rows: 2,
            columns: vec!["a".into()],
            classes: vec!["pg".into()],
            checksums: vec!["1".into(), "2".into()],
        };
        let f = format!("{TAG_DUMP}{{\"db\":\"x\"}}\nSELECT 1;\n{TAG_VERIFY}{}\n", serde_json::to_string(&m).unwrap());
        let mut rd = PgReader::new(std::io::Cursor::new(f.into_bytes()));
        while rd.next_piece().is_some() {}
        assert_eq!(rd.header.unwrap()["db"], "x");
        assert_eq!(rd.manifest, vec![m]);
    }

    #[test]
    fn classifies_statements() {
        assert!(skip_reason("ALTER TABLE public.t OWNER TO postgres").is_some());
        assert!(skip_reason("GRANT SELECT ON t TO u").is_some());
        assert!(skip_reason("CREATE DATABASE x").is_some());
        assert!(skip_reason("COMMIT").is_some());
        assert!(skip_reason("ALTER TABLE t ADD COLUMN owner text").is_none());
        assert!(skip_reason("CREATE TABLE t (id int)").is_none());
        assert!(is_data_stmt("INSERT INTO t VALUES (1)") && is_data_stmt("COPY t FROM stdin") && !is_data_stmt("CREATE TABLE t ()"));
        assert!(risk("DROP TABLE t").is_some());
        assert!(risk("INSERT INTO t VALUES (1)").is_none());
    }

    #[test]
    fn parses_create_table_names() {
        assert_eq!(create_table_name("CREATE TABLE public.users (id int)").as_deref(), Some("users"));
        assert_eq!(create_table_name("CREATE UNLOGGED TABLE IF NOT EXISTS \"Order Items\" (id int)").as_deref(), Some("Order Items"));
        assert_eq!(create_table_name("create table \"s\".\"a.b\" (x int)").as_deref(), Some("a.b"));
        assert_eq!(create_table_name("CREATE INDEX i ON t (a)"), None);
        assert_eq!(create_table_name("CREATE TABLE t(id int)").as_deref(), Some("t"));
    }

    #[test]
    fn literals_and_ordering() {
        assert_eq!(literal(None, true), "NULL");
        assert_eq!(literal(Some("12.5"), true), "12.5");
        assert_eq!(literal(Some("NaN"), true), "'NaN'");
        assert_eq!(literal(Some("12"), false), "'12'");
        assert_eq!(literal(Some("it's \\ ok"), false), "'it''s \\ ok'");
        let names: Vec<String> = ["c", "a", "b"].iter().map(|s| s.to_string()).collect();
        let deps = vec![("c".to_string(), "b".to_string()), ("b".to_string(), "a".to_string())];
        let ord: Vec<&str> = order_by_deps(&names, &deps).into_iter().map(|i| names[i].as_str()).collect();
        assert_eq!(ord, vec!["a", "b", "c"]);
        // melingkar: tetap menulis semuanya
        let cyc = vec![("a".to_string(), "b".to_string()), ("b".to_string(), "a".to_string())];
        assert_eq!(order_by_deps(&["a".to_string(), "b".to_string()], &cyc).len(), 2);
    }
}
