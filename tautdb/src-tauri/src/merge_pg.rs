//! Gabung beberapa schema PostgreSQL menjadi satu schema, nama objek diberi prefix per schema sumber
//! (mis. `hr.employees` → `app.hr_employees`).
//!
//! Alur:
//! 1. Rencana nama (bentrok antar-sumber, dengan isi schema tujuan, panjang > 63 byte) — temuan `error` memblokir.
//! 2. Tiap schema sumber di-Clone (alur Clone PostgreSQL yang sama: data terverifikasi checksum, constraint/index
//!    persis, tipe, fungsi, view, trigger, komentar, hak akses) ke schema sementara di database tujuan. Bila nama
//!    schema sumber belum dipakai (atau kosong) di database tujuan, nama itu sendiri yang dipakai sehingga rujukan
//!    antar-schema yang digabung (FK, view) tetap benar. Schema yang dirujuk disalin lebih dulu.
//! 3. Dalam SATU transaksi: objek di schema sementara diberi prefix (`ALTER … RENAME`) lalu dipindah ke schema
//!    tujuan (`ALTER … SET SCHEMA`). FK, view, default, dan trigger dilacak server lewat OID, jadi ikut otomatis.
//!    Gagal = ROLLBACK (schema tujuan tidak berubah) dan schema sementara dibersihkan.
//!
//! Isi fungsi (teks) tidak ditulis ulang: fungsi yang menyebut nama lama dilaporkan sebagai peringatan.

use crate::clone::{self, CloneReport, CloneSpec, TableResult};
use crate::clone_pg::{self, qi};
use crate::driver::pg::{self, pg_err};
use crate::merge::{self, MergePlan, MergeSpec, PlanItem};
use crate::store::ConnConfig;
use crate::transfer::{self, Issue, Progress};
use postgres::Client;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;

/// Batas identifier PostgreSQL (NAMEDATALEN − 1), dalam byte.
const MAX_NAME: usize = 63;
/// Nama tabel yang tidak mungkin ada: membuat Clone tidak menyalin tabel apa pun (daftar kosong berarti semua).
const NO_TABLE: &str = "\u{1}__ads_tidak_ada__";

/// Isi satu schema sumber yang ikut digabung.
#[derive(Debug, Clone, Default)]
pub(crate) struct PgSrc {
    pub db: String,
    pub prefix: String,
    pub tables: Vec<String>,
    pub views: Vec<String>,
    /// (tanda tangan `nama(argumen)`, FUNCTION | PROCEDURE | AGGREGATE)
    pub routines: Vec<(String, String)>,
    pub types: Vec<String>,
    /// Index, sequence, dan partisi: (nama, tabel induk teratas; kosong = sequence mandiri).
    pub others: Vec<(String, String)>,
}

/// Isi schema tujuan.
#[derive(Debug, Clone, Default)]
pub(crate) struct PgTgt {
    /// nama relasi → (relkind, tabel pemilik untuk index/sequence/partisi)
    pub rels: HashMap<String, (String, String)>,
    pub types: HashSet<String>,
    pub routines: HashSet<String>,
}

fn bare(sig: &str) -> &str {
    sig.split_once('(').map(|x| x.0).unwrap_or(sig)
}

/// Rencana nama. Relasi (tabel, view, index, sequence) berbagi satu namespace; tipe berbagi namespace dengan
/// tabel/view (tipe baris); fungsi, prosedur, dan agregat dibedakan dengan tanda tangannya.
pub(crate) fn build_plan(srcs: &[PgSrc], tgt: &PgTgt, existing: &str) -> MergePlan {
    let mut plan = MergePlan::default();
    let mut seen: HashMap<(&'static str, String), String> = HashMap::new();
    let mut existing_tables = 0;
    // Tabel yang akan di-DROP di tujuan: index/sequence miliknya ikut hilang, jadi namanya bebas dipakai.
    let mut dropped: HashSet<String> = HashSet::new();
    let mut skipped: HashSet<(String, String)> = HashSet::new();
    for s in srcs {
        for t in &s.tables {
            if let Some((k, _)) = tgt.rels.get(&format!("{}{t}", s.prefix)) {
                if k == "r" || k == "p" {
                    if existing == "drop" {
                        dropped.insert(format!("{}{t}", s.prefix));
                    } else {
                        skipped.insert((s.db.clone(), t.clone()));
                    }
                }
            }
        }
    }
    for s in srcs {
        let mut add = |kind: &str, name: &str, nss: &[&'static str], plan: &mut MergePlan| -> PlanItem {
            let tgt_name = format!("{}{name}", s.prefix);
            let obj = format!("{}.{name}", s.db);
            let mut action = "buat".to_string();
            if bare(&tgt_name).len() > MAX_NAME {
                plan.issues.push(Issue::new(
                    "error",
                    "nama",
                    &obj,
                    format!("Nama tujuan {} lebih dari {MAX_NAME} byte — perpendek prefix.", bare(&tgt_name)),
                ));
                action = "bentrok".into();
            }
            for ns in nss {
                if let Some(other) = seen.get(&(*ns, tgt_name.clone())) {
                    if other != &obj {
                        plan.issues.push(Issue::new(
                            "error",
                            "bentrok",
                            &obj,
                            format!("{other} dan {obj} sama-sama menjadi {tgt_name} — ubah prefix salah satunya."),
                        ));
                        action = "bentrok".into();
                        break;
                    }
                } else {
                    seen.insert((*ns, tgt_name.clone()), obj.clone());
                }
            }
            PlanItem { kind: kind.into(), src_db: s.db.clone(), name: name.into(), tgt_name, action }
        };
        let conflict = |plan: &mut MergePlan, it: &mut PlanItem, what: &str| {
            plan.issues.push(Issue::new(
                "error",
                "bentrok",
                &format!("{}.{}", it.src_db, it.name),
                format!("Di schema tujuan sudah ada {what} bernama {}.", it.tgt_name),
            ));
            it.action = "bentrok".into();
        };
        for t in &s.tables {
            let mut it = add("TABLE", t, &["REL", "TYPE"], &mut plan);
            if it.action == "buat" {
                match tgt.rels.get(&it.tgt_name).map(|x| x.0.as_str()) {
                    Some("r" | "p") => {
                        existing_tables += 1;
                        it.action = if existing == "drop" { "drop".into() } else { "lewati".into() };
                    }
                    Some(_) => conflict(&mut plan, &mut it, "objek lain (view/index/sequence)"),
                    None if tgt.types.contains(&it.tgt_name) => conflict(&mut plan, &mut it, "tipe"),
                    None => {}
                }
            }
            plan.items.push(it);
        }
        for v in &s.views {
            let mut it = add("VIEW", v, &["REL", "TYPE"], &mut plan);
            if it.action == "buat" && (tgt.rels.contains_key(&it.tgt_name) || tgt.types.contains(&it.tgt_name)) {
                conflict(&mut plan, &mut it, "objek");
            }
            plan.items.push(it);
        }
        for t in &s.types {
            let mut it = add("TYPE", t, &["TYPE"], &mut plan);
            let rel_with_type = tgt.rels.get(&it.tgt_name).is_some_and(|x| !matches!(x.0.as_str(), "i" | "I"));
            if it.action == "buat" && (tgt.types.contains(&it.tgt_name) || rel_with_type) {
                conflict(&mut plan, &mut it, "tipe atau tabel");
            }
            plan.items.push(it);
        }
        for (sig, kind) in &s.routines {
            let mut it = add(kind, sig, &["FUNCTION"], &mut plan);
            if it.action == "buat" && tgt.routines.contains(&it.tgt_name) {
                conflict(&mut plan, &mut it, "fungsi/prosedur dengan argumen sama");
            }
            plan.items.push(it);
        }
        for (name, owner) in &s.others {
            if !owner.is_empty() && skipped.contains(&(s.db.clone(), owner.clone())) {
                continue;
            }
            let tgt_name = format!("{}{name}", s.prefix);
            let obj = format!("{}.{name}", s.db);
            if tgt_name.len() > MAX_NAME {
                plan.issues.push(Issue::new(
                    "error",
                    "nama",
                    &obj,
                    format!("Nama tujuan {tgt_name} lebih dari {MAX_NAME} byte — perpendek prefix."),
                ));
                continue;
            }
            if let Some(other) = seen.get(&("REL", tgt_name.clone())) {
                plan.issues.push(Issue::new(
                    "error",
                    "bentrok",
                    &obj,
                    format!("{other} dan {obj} sama-sama menjadi {tgt_name} — ubah prefix."),
                ));
                continue;
            }
            seen.insert(("REL", tgt_name.clone()), obj.clone());
            if let Some((_, towner)) = tgt.rels.get(&tgt_name) {
                if !(dropped.contains(towner) || dropped.contains(&tgt_name)) {
                    plan.issues.push(Issue::new(
                        "error",
                        "bentrok",
                        &obj,
                        format!("Index/sequence/partisi {tgt_name} sudah ada di schema tujuan — ubah prefix."),
                    ));
                }
            }
        }
    }
    if existing_tables > 0 {
        let msg = if existing == "drop" {
            format!("{existing_tables} tabel sudah ada di tujuan dan akan di-DROP lalu dibuat ulang.")
        } else {
            format!("{existing_tables} tabel sudah ada di tujuan dan akan dilewati.")
        };
        plan.issues.push(Issue::new("warn", "sudah-ada", "", msg));
    }
    plan.ok = !plan.issues.iter().any(|i| i.level == "error");
    plan
}

fn strings(c: &mut Client, sql: &str, p: &[&(dyn postgres::types::ToSql + Sync)]) -> Result<Vec<String>, String> {
    Ok(c.query(sql, p).map_err(pg_err)?.into_iter().map(|r| r.get(0)).collect())
}

const NOT_EXT_CLASS: &str =
    "NOT EXISTS (SELECT 1 FROM pg_depend e WHERE e.classid = 'pg_class'::regclass AND e.objid = c.oid AND e.deptype = 'e')";

fn read_source(src: &mut Client, s: &merge::MergeSource, copy_objects: bool) -> Result<PgSrc, String> {
    if src.query_opt("SELECT 1 FROM pg_namespace WHERE nspname = $1", &[&s.db]).map_err(pg_err)?.is_none() {
        return Err(format!("Schema sumber '{}' tidak ditemukan.", s.db));
    }
    let mut o = PgSrc { db: s.db.clone(), prefix: s.prefix.clone(), ..Default::default() };
    o.tables = strings(
        src,
        &format!(
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p') AND NOT c.relispartition AND {NOT_EXT_CLASS} ORDER BY 1"
        ),
        &[&s.db],
    )?
    .into_iter()
    .filter(|t| s.tables.is_empty() || s.tables.contains(t))
    .collect();
    if copy_objects {
        o.views = strings(
            src,
            &format!(
                "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relkind IN ('v', 'm') AND {NOT_EXT_CLASS} ORDER BY 1"
            ),
            &[&s.db],
        )?;
        o.routines = src
            .query(
                "SELECT p.proname::text || '(' || pg_get_function_identity_arguments(p.oid) || ')', \
                 CASE p.prokind WHEN 'p' THEN 'PROCEDURE' WHEN 'a' THEN 'AGGREGATE' ELSE 'FUNCTION' END \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1 \
                 AND NOT EXISTS (SELECT 1 FROM pg_depend e WHERE e.classid = 'pg_proc'::regclass AND e.objid = p.oid AND e.deptype = 'e') \
                 ORDER BY 1",
                &[&s.db],
            )
            .map_err(pg_err)?
            .into_iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
    }
    // Tipe buatan (bukan tipe baris tabel, bukan array/multirange). Tipe dasar ikut fungsi I/O-nya (salin objek).
    o.types = strings(
        src,
        "SELECT t.typname::text FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
         LEFT JOIN pg_class r ON r.oid = t.typrelid \
         WHERE n.nspname = $1 AND (t.typrelid = 0 OR r.relkind = 'c') AND t.typtype IN ('e', 'd', 'r', 'c', 'b') \
         AND ($2 OR t.typtype <> 'b') \
         AND NOT EXISTS (SELECT 1 FROM pg_type a WHERE a.typarray = t.oid) \
         AND NOT EXISTS (SELECT 1 FROM pg_depend e WHERE e.classid = 'pg_type'::regclass AND e.objid = t.oid AND e.deptype = 'e') \
         ORDER BY 1",
        &[&s.db, &copy_objects],
    )?;
    o.others = src
        .query(
            "WITH RECURSIVE sel(oid, root) AS ( \
               SELECT c.oid, c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
               WHERE n.nspname = $1 AND c.relname = ANY($2) \
               UNION ALL SELECT i.inhrelid, sel.root FROM pg_inherits i JOIN sel ON i.inhparent = sel.oid) \
             SELECT c.relname::text, s.root FROM sel s JOIN pg_class c ON c.oid = s.oid WHERE c.relname <> s.root \
             UNION ALL SELECT ic.relname::text, s.root FROM sel s JOIN pg_index x ON x.indrelid = s.oid JOIN pg_class ic ON ic.oid = x.indexrelid \
             UNION ALL SELECT q.relname::text, s.root FROM sel s JOIN pg_depend d ON d.refobjid = s.oid AND d.classid = 'pg_class'::regclass \
               AND d.refclassid = 'pg_class'::regclass AND d.deptype IN ('a', 'i') JOIN pg_class q ON q.oid = d.objid AND q.relkind = 'S' \
             UNION ALL SELECT c.relname::text, '' FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
               WHERE n.nspname = $1 AND c.relkind = 'S' \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype IN ('a', 'i', 'e'))",
            &[&s.db, &o.tables],
        )
        .map_err(pg_err)?
        .into_iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    Ok(o)
}

fn read_target(tgt: &mut Client, schema: &str) -> Result<PgTgt, String> {
    let rels = tgt
        .query(
            "SELECT c.relname::text, c.relkind::text, COALESCE( \
               (SELECT t.relname::text FROM pg_index x JOIN pg_class t ON t.oid = x.indrelid WHERE x.indexrelid = c.oid), \
               (SELECT t.relname::text FROM pg_depend d JOIN pg_class t ON t.oid = d.refobjid WHERE d.classid = 'pg_class'::regclass \
                  AND d.objid = c.oid AND d.refclassid = 'pg_class'::regclass AND d.deptype IN ('a', 'i') LIMIT 1), \
               (SELECT t.relname::text FROM pg_inherits h JOIN pg_class t ON t.oid = h.inhparent WHERE h.inhrelid = c.oid LIMIT 1), '') \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1",
            &[&schema],
        )
        .map_err(pg_err)?
        .into_iter()
        .map(|r| (r.get(0), (r.get(1), r.get(2))))
        .collect();
    let types = strings(
        tgt,
        "SELECT t.typname::text FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE n.nspname = $1 \
         AND NOT EXISTS (SELECT 1 FROM pg_type a WHERE a.typarray = t.oid)",
        &[&schema],
    )?
    .into_iter()
    .collect();
    let routines = strings(
        tgt,
        "SELECT p.proname::text || '(' || pg_get_function_identity_arguments(p.oid) || ')' FROM pg_proc p \
         JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1",
        &[&schema],
    )?
    .into_iter()
    .collect();
    Ok(PgTgt { rels, types, routines })
}

/// Sumber dan tujuan adalah database yang sama di server yang sama.
fn same_database(src: &mut Client, tgt: &mut Client) -> Result<bool, String> {
    let q = "SELECT current_database()::text || '|' || COALESCE(inet_server_port()::text, '') || '|' || pg_postmaster_start_time()::text";
    let a: String = src.query_one(q, &[]).map_err(pg_err)?.get(0);
    let b: String = tgt.query_one(q, &[]).map_err(pg_err)?.get(0);
    Ok(a == b)
}

/// Rujukan antar-schema yang digabung: (schema perujuk, schema dirujuk, contoh).
fn cross_deps(src: &mut Client, schemas: &[String]) -> Result<Vec<(String, String, String)>, String> {
    Ok(src
        .query(
            "WITH d AS (SELECT d.classid, d.objid, d.objsubid, d.refclassid, d.refobjid, d.refobjsubid, \
               CASE d.classid \
                 WHEN 'pg_class'::regclass THEN (SELECT relnamespace FROM pg_class WHERE oid = d.objid) \
                 WHEN 'pg_proc'::regclass THEN (SELECT pronamespace FROM pg_proc WHERE oid = d.objid) \
                 WHEN 'pg_type'::regclass THEN (SELECT typnamespace FROM pg_type WHERE oid = d.objid) \
                 WHEN 'pg_constraint'::regclass THEN (SELECT connamespace FROM pg_constraint WHERE oid = d.objid) \
                 WHEN 'pg_rewrite'::regclass THEN (SELECT c.relnamespace FROM pg_rewrite r JOIN pg_class c ON c.oid = r.ev_class WHERE r.oid = d.objid) \
                 WHEN 'pg_trigger'::regclass THEN (SELECT c.relnamespace FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid WHERE t.oid = d.objid) \
                 WHEN 'pg_attrdef'::regclass THEN (SELECT c.relnamespace FROM pg_attrdef a JOIN pg_class c ON c.oid = a.adrelid WHERE a.oid = d.objid) \
               END AS a, \
               CASE d.refclassid \
                 WHEN 'pg_class'::regclass THEN (SELECT relnamespace FROM pg_class WHERE oid = d.refobjid) \
                 WHEN 'pg_proc'::regclass THEN (SELECT pronamespace FROM pg_proc WHERE oid = d.refobjid) \
                 WHEN 'pg_type'::regclass THEN (SELECT typnamespace FROM pg_type WHERE oid = d.refobjid) \
               END AS b \
             FROM pg_depend d WHERE d.deptype = 'n') \
             SELECT na.nspname::text, nb.nspname::text, \
               min(pg_describe_object(d.classid, d.objid, d.objsubid) || ' → ' || pg_describe_object(d.refclassid, d.refobjid, d.refobjsubid)) \
             FROM d JOIN pg_namespace na ON na.oid = d.a JOIN pg_namespace nb ON nb.oid = d.b \
             WHERE d.a <> d.b AND na.nspname = ANY($1) AND nb.nspname = ANY($1) GROUP BY 1, 2 ORDER BY 1, 2",
            &[&schemas],
        )
        .map_err(pg_err)?
        .into_iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect())
}

/// Urutan salin: schema yang dirujuk lebih dulu (urutan pilihan dipertahankan; siklus dibiarkan).
pub(crate) fn order_sources(names: &[String], deps: &[(String, String)]) -> Vec<String> {
    let mut left: Vec<String> = names.to_vec();
    let mut out = Vec::new();
    while !left.is_empty() {
        let pick = left.iter().position(|a| !deps.iter().any(|(x, y)| x == a && y != a && left.contains(y))).unwrap_or(0);
        out.push(left.remove(pick));
    }
    out
}

/// Schema sementara untuk satu sumber di database tujuan.
#[derive(Debug, Clone)]
struct Stage {
    src: String,
    name: String,
    /// Schema sudah ada (kosong) sebelum Gabung: tidak di-DROP, isinya saja yang dibersihkan bila gagal.
    reused: bool,
}

enum SchemaState {
    Absent,
    Empty,
    Used,
}

fn schema_state(tgt: &mut Client, name: &str) -> Result<SchemaState, String> {
    let r = tgt
        .query_opt(
            "SELECT (SELECT count(*) FROM pg_class c WHERE c.relnamespace = n.oid) \
               + (SELECT count(*) FROM pg_type t WHERE t.typnamespace = n.oid) \
               + (SELECT count(*) FROM pg_proc p WHERE p.pronamespace = n.oid) FROM pg_namespace n WHERE n.nspname = $1",
            &[&name],
        )
        .map_err(pg_err)?;
    Ok(match r.map(|r| r.get::<_, i64>(0)) {
        None => SchemaState::Absent,
        Some(0) => SchemaState::Empty,
        Some(_) => SchemaState::Used,
    })
}

struct Prepared {
    plan: MergePlan,
    srcs: Vec<PgSrc>,
    stages: Vec<Stage>,
}

fn prepare(src: &mut Client, tgt: &mut Client, spec: &MergeSpec) -> Result<Prepared, String> {
    let same_db = same_database(src, tgt)?;
    if same_db && spec.sources.iter().any(|s| s.db == spec.tgt_db) {
        return Err("Schema tujuan tidak boleh salah satu schema sumber di database yang sama — pakai schema baru.".into());
    }
    let mut srcs = Vec::new();
    for s in &spec.sources {
        srcs.push(read_source(src, s, spec.copy_objects)?);
    }
    let tstate = read_target(tgt, &spec.tgt_db)?;
    let mut plan = build_plan(&srcs, &tstate, &spec.existing);

    let names: Vec<String> = spec.sources.iter().map(|s| s.db.clone()).collect();
    let deps = cross_deps(src, &names)?;
    let order = order_sources(&names, &deps.iter().map(|(a, b, _)| (a.clone(), b.clone())).collect::<Vec<_>>());
    let mut stages = Vec::new();
    let mut taken: HashSet<String> = HashSet::new();
    for (i, db) in order.iter().enumerate() {
        let (free, reused) = if same_db || *db == spec.tgt_db {
            (false, false)
        } else {
            match schema_state(tgt, db)? {
                SchemaState::Absent => (true, false),
                SchemaState::Empty => (true, true),
                SchemaState::Used => (false, false),
            }
        };
        let name = if free {
            db.clone()
        } else {
            let mut k = i;
            loop {
                let n = format!("__ads_mrg_{k}");
                if !taken.contains(&n) && matches!(schema_state(tgt, &n)?, SchemaState::Absent) && !names.contains(&n) {
                    break n;
                }
                k += 1;
            }
        };
        taken.insert(name.clone());
        stages.push(Stage { src: db.clone(), name, reused });
    }
    for (a, b, example) in &deps {
        let st = stages.iter().find(|s| &s.src == b).map(|s| s.name.as_str()).unwrap_or("");
        if st != b {
            let why = if same_db {
                "sumber dan tujuan database yang sama".to_string()
            } else {
                format!("schema {b} sudah berisi objek di database tujuan")
            };
            plan.issues.push(Issue::new(
                "error",
                "rujukan",
                a,
                format!(
                    "Schema {a} merujuk schema {b} ({example}). Agar rujukan ini tetap benar, {b} harus disalin dulu dengan nama aslinya di database tujuan — tidak bisa karena {why}. Gabung ke database lain, atau gabung schema yang saling merujuk secara terpisah."
                ),
            ));
        }
    }
    plan.ok = !plan.issues.iter().any(|i| i.level == "error");
    Ok(Prepared { plan, srcs, stages })
}

/// Pratinjau (hanya membaca kedua server).
pub(crate) fn preflight(spec: &MergeSpec, sc: &ConnConfig, tc: &ConnConfig) -> Result<MergePlan, String> {
    let mut src = pg::connect(sc)?;
    let mut tgt = pg::connect(tc)?;
    Ok(prepare(&mut src, &mut tgt, spec)?.plan)
}

/// Bersihkan schema sementara setelah gagal: yang dibuat Gabung di-DROP CASCADE; yang dipakai ulang (tadinya kosong)
/// dikosongkan lagi.
fn cleanup(tgt: &mut Client, stages: &[Stage], created: &HashSet<String>) -> Vec<String> {
    let mut notes = Vec::new();
    for st in stages.iter().filter(|s| created.contains(&s.name)) {
        let sql = if st.reused {
            let stmts = strings(
                tgt,
                "SELECT format('DROP %s IF EXISTS %I.%I CASCADE', CASE c.relkind WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED VIEW' \
                   WHEN 'S' THEN 'SEQUENCE' WHEN 'f' THEN 'FOREIGN TABLE' WHEN 'c' THEN 'TYPE' ELSE 'TABLE' END, n.nspname, c.relname) \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'S', 'f', 'c') \
                 UNION ALL SELECT format('DROP ROUTINE IF EXISTS %I.%I(%s) CASCADE', n.nspname, p.proname, pg_get_function_identity_arguments(p.oid)) \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1 AND p.prokind <> 'a' \
                 UNION ALL SELECT format('DROP AGGREGATE IF EXISTS %I.%I(%s) CASCADE', n.nspname, p.proname, \
                   CASE WHEN p.pronargs = 0 THEN '*' ELSE pg_get_function_identity_arguments(p.oid) END) \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1 AND p.prokind = 'a' \
                 UNION ALL SELECT format('DROP TYPE IF EXISTS %I.%I CASCADE', n.nspname, t.typname) FROM pg_type t \
                 JOIN pg_namespace n ON n.oid = t.typnamespace WHERE n.nspname = $1 AND t.typrelid = 0 \
                 AND NOT EXISTS (SELECT 1 FROM pg_type a WHERE a.typarray = t.oid) AND t.typtype <> 'm'",
                &[&st.name],
            )
            .unwrap_or_default();
            for s in &stmts {
                let _ = tgt.batch_execute(s);
            }
            continue;
        } else {
            format!("DROP SCHEMA IF EXISTS {} CASCADE", qi(&st.name))
        };
        if let Err(e) = tgt.batch_execute(&sql) {
            notes.push(format!("schema sementara {} tidak bisa dihapus: {}", st.name, pg_err(e)));
        }
    }
    notes
}

/// Beri prefix semua objek di schema sementara lalu pindahkan ke schema tujuan (di dalam transaksi pemanggil).
fn rename_and_move(tgt: &mut Client, st: &str, prefix: &str, dest: &str) -> Result<usize, String> {
    let run = |tgt: &mut Client, stmts: Vec<String>| -> Result<usize, String> {
        let n = stmts.len();
        for s in stmts {
            tgt.batch_execute(&s).map_err(|e| format!("{s}: {}", pg_err(e)))?;
        }
        Ok(n)
    };
    if !prefix.is_empty() {
        // Index dulu (mengganti nama index constraint juga mengganti nama constraint-nya), lalu relasi, tipe, routine.
        let renames = strings(
            tgt,
            "SELECT format('ALTER INDEX %I.%I RENAME TO %I', n.nspname, c.relname, $2 || c.relname) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ('i', 'I') \
             UNION ALL SELECT format('ALTER %s %I.%I RENAME TO %I', CASE c.relkind WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED VIEW' \
               WHEN 'S' THEN 'SEQUENCE' WHEN 'f' THEN 'FOREIGN TABLE' WHEN 'c' THEN 'TYPE' ELSE 'TABLE' END, n.nspname, c.relname, $2 || c.relname) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'S', 'f', 'c') \
             UNION ALL SELECT format('ALTER %s %I.%I RENAME TO %I', CASE t.typtype WHEN 'd' THEN 'DOMAIN' ELSE 'TYPE' END, n.nspname, t.typname, $2 || t.typname) \
             FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE n.nspname = $1 AND t.typrelid = 0 \
               AND t.typtype IN ('e', 'd', 'r', 'm', 'b') AND NOT EXISTS (SELECT 1 FROM pg_type a WHERE a.typarray = t.oid)",
            &[&st, &prefix],
        )?;
        run(tgt, renames)?;
        // Routine dihitung SETELAH tipe diganti nama: argumennya (mis. konstruktor tipe range) memakai nama tipe yang baru.
        let renames = strings(
            tgt,
            "SELECT format('ALTER %s %I.%I(%s) RENAME TO %I', CASE p.prokind WHEN 'a' THEN 'AGGREGATE' ELSE 'ROUTINE' END, \
               n.nspname, p.proname, CASE WHEN p.prokind = 'a' AND p.pronargs = 0 THEN '*' ELSE pg_get_function_identity_arguments(p.oid) END, \
               $2 || p.proname) \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1",
            &[&st, &prefix],
        )?;
        run(tgt, renames)?;
    }
    // Pindah: tabel membawa index, constraint, sequence miliknya, dan tipe barisnya. Partisi dipindah satu per satu.
    let moves = strings(
        tgt,
        "SELECT format('ALTER %s %I.%I SET SCHEMA %I', CASE c.relkind WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED VIEW' \
           WHEN 'S' THEN 'SEQUENCE' WHEN 'f' THEN 'FOREIGN TABLE' WHEN 'c' THEN 'TYPE' ELSE 'TABLE' END, n.nspname, c.relname, $2::text) \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'S', 'f', 'c') \
           AND NOT (c.relkind = 'S' AND EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype IN ('a', 'i'))) \
         UNION ALL SELECT format('ALTER %s %I.%I SET SCHEMA %I', CASE t.typtype WHEN 'd' THEN 'DOMAIN' ELSE 'TYPE' END, n.nspname, t.typname, $2::text) \
         FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE n.nspname = $1 AND t.typrelid = 0 \
           AND t.typtype IN ('e', 'd', 'r', 'm', 'b') AND NOT EXISTS (SELECT 1 FROM pg_type a WHERE a.typarray = t.oid)",
        &[&st, &dest],
    )?;
    let mut n = run(tgt, moves)?;
    // Routine sesudah tipe: argumen bertipe schema ini kini memakai schema tujuan.
    let moves = strings(
        tgt,
        "SELECT format('ALTER %s %I.%I(%s) SET SCHEMA %I', CASE p.prokind WHEN 'a' THEN 'AGGREGATE' ELSE 'ROUTINE' END, \
           n.nspname, p.proname, CASE WHEN p.prokind = 'a' AND p.pronargs = 0 THEN '*' ELSE pg_get_function_identity_arguments(p.oid) END, $2::text) \
         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1",
        &[&st, &dest],
    )?;
    n += run(tgt, moves)?;
    let left = strings(
        tgt,
        "SELECT pg_describe_object(classid, objid, 0) FROM ( \
           SELECT 'pg_class'::regclass AS classid, c.oid AS objid FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 \
           UNION ALL SELECT 'pg_type'::regclass, t.oid FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE n.nspname = $1 \
           UNION ALL SELECT 'pg_proc'::regclass, p.oid FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1) x LIMIT 10",
        &[&st],
    )?;
    if !left.is_empty() {
        return Err(format!("Objek berikut tidak bisa dipindah dari schema sementara {st}: {}", left.join(", ")));
    }
    Ok(n)
}

/// Fungsi yang isinya (teks) masih menyebut nama lama: tidak ditulis ulang, hanya dilaporkan.
fn body_warnings(src: &mut Client, s: &PgSrc, merged: &[String]) -> Result<Option<String>, String> {
    let rows = src
        .query(
            "SELECT p.proname::text, COALESCE(p.prosrc, ''), COALESCE(array_to_string(p.proconfig, ','), '') \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace JOIN pg_language l ON l.oid = p.prolang \
             WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') AND l.lanname NOT IN ('c', 'internal')",
            &[&s.db],
        )
        .map_err(pg_err)?;
    let mut names: HashSet<String> = HashSet::new();
    if !s.prefix.is_empty() {
        names.extend(s.tables.iter().chain(&s.views).chain(&s.types).map(|x| x.to_lowercase()));
        names.extend(s.routines.iter().map(|(sig, _)| bare(sig).to_lowercase()));
    }
    let mut hits = Vec::new();
    for r in rows {
        let (fname, body, cfg): (String, String, String) = (r.get(0), r.get(1), r.get(2));
        let low = body.to_lowercase();
        let words: HashSet<&str> = low.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
        let mut why: Vec<String> = names.iter().filter(|n| words.contains(n.as_str())).take(3).cloned().collect();
        for m in merged {
            let ml = m.to_lowercase();
            if low.contains(&format!("{ml}.")) || low.contains(&format!("\"{ml}\".")) || cfg.to_lowercase().contains(&ml) {
                why.push(format!("schema {m}"));
            }
        }
        if !why.is_empty() {
            why.sort();
            why.dedup();
            hits.push(format!("{fname} ({})", why.join(", ")));
        }
    }
    if hits.is_empty() {
        return Ok(None);
    }
    let shown: Vec<String> = hits.iter().take(10).cloned().collect();
    let more = if hits.len() > 10 { format!(" (+{} lainnya)", hits.len() - 10) } else { String::new() };
    Ok(Some(format!(
        "Isi fungsi tidak ditulis ulang dan masih menyebut nama lama (tanpa prefix) atau schema sumber: {}{more}. Periksa dan sesuaikan setelah digabung.",
        shown.join("; ")
    )))
}

pub(crate) fn run_inner(
    spec: &MergeSpec,
    sc: &ConnConfig,
    tc: &ConnConfig,
    job: &str,
    progress: &dyn Fn(Progress),
    rep: &mut CloneReport,
) -> Result<(), String> {
    let mut src = pg::connect(sc)?;
    let mut tgt = pg::connect(tc)?;
    // Rencana dihitung ulang dari keadaan server saat ini — bukan dari pratinjau di UI.
    let Prepared { plan, srcs, stages } = prepare(&mut src, &mut tgt, spec)?;
    rep.issues.extend(plan.issues.iter().cloned());
    if !plan.ok {
        return Err(
            "Penggabungan tidak dijalankan: ada bentrok nama, nama terlalu panjang, atau rujukan antar-schema (lihat temuan).".into()
        );
    }
    let create_tgt = crate::designer_pg::create_schema_sql(&spec.tgt_db)?.replacen("CREATE SCHEMA", "CREATE SCHEMA IF NOT EXISTS", 1);
    tgt.batch_execute(&create_tgt).map_err(pg_err)?;

    let merged: Vec<String> = spec.sources.iter().map(|s| s.db.clone()).collect();
    let mut created: HashSet<String> = HashSet::new();
    let res = (|| -> Result<(), String> {
        for (i, st) in stages.iter().enumerate() {
            if transfer::CANCEL.load(Ordering::SeqCst) {
                return Err("Dibatalkan oleh pengguna.".into());
            }
            let s = srcs.iter().find(|x| x.db == st.src).ok_or("sumber hilang")?;
            if !st.reused {
                tgt.batch_execute(&format!("CREATE SCHEMA {}", qi(&st.name)))
                    .map_err(|e| format!("Schema sementara {}: {}", st.name, pg_err(e)))?;
            }
            created.insert(st.name.clone());
            let tables: Vec<String> = plan
                .items
                .iter()
                .filter(|it| it.kind == "TABLE" && it.src_db == s.db && it.action != "lewati")
                .map(|it| it.name.clone())
                .collect();
            for it in plan.items.iter().filter(|it| it.kind == "TABLE" && it.src_db == s.db && it.action == "lewati") {
                rep.tables.push(TableResult {
                    table: it.tgt_name.clone(),
                    status: "dilewati".into(),
                    message: "Tabel sudah ada di tujuan.".into(),
                    source: format!("{}.{}", s.db, it.name),
                    ..Default::default()
                });
            }
            let cspec = CloneSpec {
                src_conn: spec.src_conn.clone(),
                src_db: s.db.clone(),
                tgt_conn: spec.tgt_conn.clone(),
                tgt_db: st.name.clone(),
                tables: if tables.is_empty() { vec![NO_TABLE.into()] } else { tables },
                convert_innodb: false,
                fix_zero_dates: false,
                row_format_dynamic: false,
                to_utf8mb4: false,
                existing: "skip".into(),
                confirm_drop: false,
                copy_objects: spec.copy_objects,
                copy_owner: false,
                copy_large_objects: false,
            };
            let label = format!("[{}/{}] {}", i + 1, stages.len(), s.db);
            let sub = |p: Progress| progress(Progress { message: format!("{label} · {}", p.message), ..p });
            let mut part = clone::new_report("merge", &s.db, &st.name);
            clone_pg::run_inner(&cspec, sc, tc, job, &sub, &mut part)?;
            let pre = |n: &str| format!("{}{n}", s.prefix);
            for mut t in part.tables {
                t.source = format!("{}.{}", s.db, t.table);
                t.table = pre(&t.table);
                rep.tables.push(t);
            }
            for mut f in part.foreign_keys {
                f.source = s.db.clone();
                f.table = pre(&f.table);
                rep.foreign_keys.push(f);
            }
            for mut o in part.objects {
                o.source = s.db.clone();
                o.table = format!("{}.{}", s.db, o.table);
                rep.objects.push(o);
            }
            for mut x in part.issues {
                x.object = format!("{}: {}", s.db, x.object);
                rep.issues.push(x);
            }
        }

        // FK dan view yang gagal karena schema yang dirujuk belum ada (siklus) dicoba lagi selama masih ada kemajuan.
        loop {
            let mut progressed = false;
            for r in rep.foreign_keys.iter_mut().chain(rep.objects.iter_mut()) {
                let retry = r.status == "gagal"
                    && (r.ddl.starts_with("ALTER TABLE")
                        || r.ddl.starts_with("CREATE VIEW")
                        || r.ddl.starts_with("CREATE MATERIALIZED VIEW"));
                if retry && tgt.batch_execute(&r.ddl).is_ok() {
                    r.status = "ok".into();
                    r.message = "Terpasang setelah semua schema tersalin.".into();
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }

        progress(Progress {
            job: job.into(),
            stage: "pindah".into(),
            done: 0,
            total: 0,
            message: format!("Beri prefix & pindahkan ke {}", spec.tgt_db),
        });
        tgt.batch_execute("BEGIN").map_err(pg_err)?;
        let moved = (|| -> Result<usize, String> {
            for it in plan.items.iter().filter(|it| it.kind == "TABLE" && it.action == "drop") {
                tgt.batch_execute(&format!("DROP TABLE {}.{}", qi(&spec.tgt_db), qi(&it.tgt_name)))
                    .map_err(|e| format!("DROP tabel lama {}: {}", it.tgt_name, pg_err(e)))?;
            }
            let mut n = 0;
            for st in &stages {
                let s = srcs.iter().find(|x| x.db == st.src).ok_or("sumber hilang")?;
                n += rename_and_move(&mut tgt, &st.name, &s.prefix, &spec.tgt_db)?;
            }
            Ok(n)
        })();
        match moved {
            Ok(n) => {
                tgt.batch_execute("COMMIT").map_err(pg_err)?;
                rep.objects.push(TableResult {
                    table: spec.tgt_db.clone(),
                    status: "ok".into(),
                    verdict: "PINDAH".into(),
                    message: format!("{n} objek diberi prefix dan dipindah ke {} dalam satu transaksi.", spec.tgt_db),
                    ..Default::default()
                });
                Ok(())
            }
            Err(e) => {
                let _ = tgt.batch_execute("ROLLBACK");
                Err(format!("Pemindahan ke schema tujuan dibatalkan (ROLLBACK, schema {} tidak berubah): {e}", spec.tgt_db))
            }
        }
    })();
    if let Err(e) = res {
        let notes = cleanup(&mut tgt, &stages, &created);
        let extra = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join("; ")) };
        return Err(format!("{e} Schema sementara dibersihkan{extra}."));
    }
    for st in stages.iter().filter(|s| !s.reused) {
        if let Err(e) = tgt.batch_execute(&format!("DROP SCHEMA {}", qi(&st.name))) {
            rep.issues.push(Issue::new("warn", "gabung", &st.name, format!("Schema sementara tidak bisa dihapus: {}", pg_err(e))));
        }
    }
    if spec.copy_objects {
        for s in &srcs {
            if let Some(w) = body_warnings(&mut src, s, &merged)? {
                rep.issues.push(Issue::new("warn", "rujukan", &s.db, w));
            }
        }
    }
    progress(Progress { job: job.into(), stage: "selesai".into(), done: 1, total: 1, message: "Selesai".into() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(db: &str, prefix: &str, tables: &[&str]) -> PgSrc {
        PgSrc { db: db.into(), prefix: prefix.into(), tables: tables.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn plan_collisions_existing_and_others() {
        let mut a = src("public", "", &["hr_emp", "kota"]);
        a.others = vec![("kota_pkey".into(), "kota".into())];
        let mut b = src("hr", "hr_", &["emp", "cuti"]);
        b.views = vec!["v".into()];
        b.routines = vec![("hitung(a integer)".into(), "FUNCTION".into())];
        b.types = vec!["status".into()];
        b.others = vec![("cuti_pkey".into(), "cuti".into())];
        let mut t = PgTgt::default();
        t.rels.insert("hr_cuti".into(), ("r".into(), "".into()));
        t.rels.insert("hr_cuti_pkey".into(), ("i".into(), "hr_cuti".into()));
        t.rels.insert("kota_pkey".into(), ("i".into(), "kota_lama".into()));
        t.types.insert("hr_status".into());
        t.routines.insert("hr_hitung(a integer)".into());
        let p = build_plan(&[a.clone(), b.clone()], &t, "skip");
        assert!(!p.ok);
        let errs: Vec<&str> = p.issues.iter().filter(|i| i.level == "error").map(|i| i.object.as_str()).collect();
        assert!(errs.contains(&"hr.emp"), "public.hr_emp vs hr.emp: {errs:?}");
        assert!(errs.contains(&"hr.status") && errs.contains(&"hr.hitung(a integer)"), "{errs:?}");
        assert!(errs.contains(&"public.kota_pkey"), "index bentrok dengan index tabel lain: {errs:?}");
        assert!(!errs.contains(&"hr.cuti_pkey"), "index tabel yang dilewati tidak dihitung: {errs:?}");
        let cuti = p.items.iter().find(|i| i.name == "cuti").unwrap();
        assert_eq!((cuti.tgt_name.as_str(), cuti.action.as_str()), ("hr_cuti", "lewati"));
        // drop: index milik tabel yang di-DROP boleh dipakai lagi.
        let p = build_plan(&[b], &t, "drop");
        assert!(!p.issues.iter().any(|i| i.object == "hr.cuti_pkey"), "{:?}", p.issues);
        let long = src("x", &"p".repeat(60), &["tabel"]);
        let p = build_plan(&[long], &PgTgt::default(), "skip");
        assert!(!p.ok && p.issues[0].message.contains("63"));
    }

    #[test]
    fn source_order_follows_references() {
        let names: Vec<String> = ["hr", "core", "sales"].iter().map(|s| s.to_string()).collect();
        let deps = vec![("hr".to_string(), "core".to_string()), ("sales".to_string(), "hr".to_string())];
        assert_eq!(order_sources(&names, &deps), vec!["core", "hr", "sales"]);
        // Siklus: urutan pilihan dipertahankan.
        let cyc = vec![("hr".to_string(), "core".to_string()), ("core".to_string(), "hr".to_string())];
        assert_eq!(order_sources(&names[..2], &cyc), vec!["hr", "core"]);
    }
}
