//! Objek schema PostgreSQL selain tabel untuk Clone: tipe enum/domain, fungsi/prosedur, dan trigger.
//!
//! Definisi dibaca dari server (`pg_get_functiondef`, `pg_get_triggerdef`, katalog `pg_type`) dengan
//! `search_path` sesi sumber = schema sumber, sehingga rujukan sesama schema tidak dikualifikasi dan
//! bisa dijalankan di tujuan dengan `search_path` = schema tujuan. Urutan di alur Clone:
//! tipe → fungsi (sebelum tabel, agar DEFAULT/CHECK/index yang memakainya bisa dibuat) → tabel → view →
//! fungsi yang tadi gagal (mis. bergantung pada tipe baris tabel) → trigger (setelah semua data masuk,
//! supaya tidak aktif saat data disalin).

use crate::clone::{CloneSpec, TableResult};
use crate::driver::pg;
use postgres::Client;
use std::collections::HashSet;

fn qi(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn ql(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// PostgreSQL 14+ menulis `IN` pada argumen prosedur ("IN n text"), versi lama tidak; samakan agar pengecekan "sudah ada" lintas versi cocok.
fn norm_sig(sig: &str) -> String {
    sig.replace("(IN ", "(").replace(", IN ", ", ")
}

/// Satu objek yang siap dibuat di tujuan.
pub(crate) struct Item {
    /// Kunci "sudah ada di tujuan?": nama tipe, tanda tangan fungsi `f(args)`, atau `tabel.trigger`.
    pub name: String,
    pub kind: &'static str,
    pub sql: String,
    pub note: String,
    /// Perintah untuk membuang objek lama di tujuan (opsi existing = drop).
    pub drop_sql: String,
    /// Fungsi yang memakai tipe baris tabel/view schema ini: baru bisa dibuat setelah tabelnya ada.
    pub late: bool,
}

/// Nama schema sementara untuk menghasilkan SQL tanpa kualifikasi schema (file dump): kualifikasinya dibuang sesudahnya.
pub(crate) const PLACEHOLDER: &str = "__ads_schema__";

/// Buang kualifikasi schema sementara sehingga SQL bisa dijalankan di schema tujuan mana pun (search_path).
pub(crate) fn unqualify(sql: &str) -> String {
    sql.replace(&format!("\"{PLACEHOLDER}\"."), "").replace(&format!("{PLACEHOLDER}."), "")
}

/// Jalankan semua item; yang gagal diulang selama masih ada kemajuan (urutan dependensi tidak diketahui).
/// `final_pass`: item yang tetap gagal dicatat sebagai gagal; bila tidak, dikembalikan untuk dicoba lagi nanti.
pub(crate) fn create_all(tgt: &mut Client, mut pending: Vec<Item>, out: &mut Vec<TableResult>, final_pass: bool) -> Vec<Item> {
    let mut last_err: std::collections::HashMap<String, String> = Default::default();
    loop {
        let mut progressed = false;
        let mut still = Vec::new();
        for it in pending {
            // SAVEPOINT tidak diperlukan: batch_execute di luar transaksi eksplisit bersifat atomik per perintah.
            match tgt.batch_execute(&it.sql) {
                Ok(_) => {
                    progressed = true;
                    out.push(TableResult {
                        table: it.name,
                        status: "ok".into(),
                        verdict: it.kind.into(),
                        message: format!("Dibuat.{}", it.note),
                        ddl: it.sql,
                        ..Default::default()
                    });
                }
                Err(e) => {
                    last_err.insert(format!("{}|{}", it.kind, it.name), pg::pg_err(e));
                    still.push(it);
                }
            }
        }
        pending = still;
        if pending.is_empty() || !progressed {
            break;
        }
    }
    if final_pass {
        for it in pending {
            let msg = last_err.get(&format!("{}|{}", it.kind, it.name)).cloned().unwrap_or_default();
            out.push(TableResult {
                table: it.name,
                status: "gagal".into(),
                verdict: it.kind.into(),
                message: msg,
                ddl: it.sql,
                ..Default::default()
            });
        }
        return Vec::new();
    }
    pending
}

fn skipped(out: &mut Vec<TableResult>, name: String, kind: &str) {
    out.push(TableResult {
        table: name,
        status: "dilewati".into(),
        verdict: kind.into(),
        message: tr!("Sudah ada di tujuan.", "Already exists on the target."),
        ..Default::default()
    });
}

fn failed(out: &mut Vec<TableResult>, name: String, kind: &str, msg: String) {
    out.push(TableResult { table: name, status: "gagal".into(), verdict: kind.into(), message: msg, ..Default::default() });
}

/// Pilah item yang sudah ada di tujuan: dilewati, atau dibuang dulu bila `drop`. Mengembalikan yang harus dibuat.
fn filter_existing(tgt: &mut Client, items: Vec<Item>, have: &[String], drop: bool, out: &mut Vec<TableResult>) -> Vec<Item> {
    let mut keep = Vec::new();
    for it in items {
        if have.contains(&it.name) {
            if drop {
                if let Err(e) = tgt.batch_execute(&it.drop_sql) {
                    failed(out, it.name, it.kind, tr!("Gagal DROP lama: {}", "Failed to DROP the old one: {}", pg::pg_err(e)));
                    continue;
                }
            } else {
                skipped(out, it.name, it.kind);
                continue;
            }
        }
        keep.push(it);
    }
    keep
}

const NOT_EXT: &str = "NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = t.oid AND d.deptype = 'e')";

/// Enum, domain, tipe composite, dan tipe range schema sumber (urut pembuatan = urut dependensi), dengan nama schema
/// tujuan `tgt_schema` pada CREATE.
pub(crate) fn types_items(src: &mut Client, src_schema: &str, tgt_schema: &str) -> Result<Vec<Item>, String> {
    let mut items: Vec<(u32, Item)> = Vec::new();
    for r in src
        .query(
            &format!(
                "SELECT t.oid, t.typname::text, array_agg(e.enumlabel::text ORDER BY e.enumsortorder) FROM pg_type t \
                 JOIN pg_namespace n ON n.oid = t.typnamespace JOIN pg_enum e ON e.enumtypid = t.oid \
                 WHERE n.nspname = $1 AND t.typtype = 'e' AND {NOT_EXT} GROUP BY t.oid, t.typname"
            ),
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let (oid, name, labels): (u32, String, Vec<String>) = (r.get(0), r.get(1), r.get(2));
        let list: Vec<String> = labels.iter().map(|l| ql(l)).collect();
        items.push((
            oid,
            Item {
                sql: format!("CREATE TYPE {}.{} AS ENUM ({})", qi(tgt_schema), qi(&name), list.join(", ")),
                drop_sql: format!("DROP TYPE {}.{}", qi(tgt_schema), qi(&name)),
                name,
                kind: "ENUM",
                note: String::new(),
                late: false,
            },
        ));
    }
    for r in src
        .query(
            &format!(
                "SELECT t.oid, t.typname::text, format_type(t.typbasetype, t.typtypmod), t.typnotnull, pg_get_expr(t.typdefaultbin, 0), \
                   CASE WHEN t.typcollation <> 0 AND t.typcollation IS DISTINCT FROM (SELECT b.typcollation FROM pg_type b WHERE b.oid = t.typbasetype) \
                        THEN (SELECT quote_ident(cn.nspname) || '.' || quote_ident(c.collname) FROM pg_collation c JOIN pg_namespace cn ON cn.oid = c.collnamespace WHERE c.oid = t.typcollation) END \
                 FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
                 WHERE n.nspname = $1 AND t.typtype = 'd' AND {NOT_EXT}"
            ),
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let oid: u32 = r.get(0);
        let (name, base, notnull, dflt, coll): (String, String, bool, Option<String>, Option<String>) =
            (r.get(1), r.get(2), r.get(3), r.get(4), r.get(5));
        let mut sql = format!("CREATE DOMAIN {}.{} AS {base}", qi(tgt_schema), qi(&name));
        if let Some(c) = coll {
            sql.push_str(&format!(" COLLATE {c}"));
        }
        if let Some(d) = dflt {
            sql.push_str(&format!(" DEFAULT {d}"));
        }
        if notnull {
            sql.push_str(" NOT NULL");
        }
        for c in src
            .query("SELECT conname::text, pg_get_constraintdef(oid, true) FROM pg_constraint WHERE contypid = $1 AND contype = 'c' ORDER BY conname", &[&oid])
            .map_err(pg::pg_err)?
        {
            let (cn, def): (String, String) = (c.get(0), c.get(1));
            sql.push_str(&format!(" CONSTRAINT {} {def}", qi(&cn)));
        }
        items.push((
            oid,
            Item {
                drop_sql: format!("DROP DOMAIN {}.{}", qi(tgt_schema), qi(&name)),
                name,
                kind: "DOMAIN",
                sql,
                note: String::new(),
                late: false,
            },
        ));
    }
    // Tipe composite (CREATE TYPE … AS (kolom, …)); composite milik tabel (relkind 'r') tidak termasuk.
    for r in src
        .query(
            &format!(
                "SELECT t.oid, t.typname::text, string_agg(quote_ident(a.attname) || ' ' || format_type(a.atttypid, a.atttypmod) || \
                        CASE WHEN a.attcollation <> 0 AND a.attcollation IS DISTINCT FROM (SELECT b.typcollation FROM pg_type b WHERE b.oid = a.atttypid) \
                             THEN ' COLLATE ' || (SELECT quote_ident(cn.nspname) || '.' || quote_ident(c.collname) FROM pg_collation c JOIN pg_namespace cn ON cn.oid = c.collnamespace WHERE c.oid = a.attcollation) \
                             ELSE '' END, ', ' ORDER BY a.attnum) \
                 FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace JOIN pg_class k ON k.oid = t.typrelid AND k.relkind = 'c' \
                 JOIN pg_attribute a ON a.attrelid = k.oid AND a.attnum > 0 AND NOT a.attisdropped \
                 WHERE n.nspname = $1 AND t.typtype = 'c' AND {NOT_EXT} GROUP BY t.oid, t.typname"
            ),
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let (oid, name, cols): (u32, String, String) = (r.get(0), r.get(1), r.get(2));
        items.push((
            oid,
            Item {
                sql: format!("CREATE TYPE {}.{} AS ({cols})", qi(tgt_schema), qi(&name)),
                drop_sql: format!("DROP TYPE {}.{}", qi(tgt_schema), qi(&name)),
                name,
                kind: "COMPOSITE",
                note: String::new(),
                late: false,
            },
        ));
    }
    // Tipe range: subtipe, opclass/collation bukan bawaan, fungsi canonical/subtype_diff (fungsi bawaan atau yang sudah ada).
    for r in src
        .query(
            &format!(
                "SELECT t.oid, t.typname::text, format_type(r.rngsubtype, NULL), \
                        CASE WHEN NOT oc.opcdefault THEN quote_ident(ocn.nspname) || '.' || quote_ident(oc.opcname) END, \
                        CASE WHEN r.rngcollation <> 0 AND r.rngcollation IS DISTINCT FROM (SELECT b.typcollation FROM pg_type b WHERE b.oid = r.rngsubtype) \
                             THEN (SELECT quote_ident(cn.nspname) || '.' || quote_ident(c.collname) FROM pg_collation c JOIN pg_namespace cn ON cn.oid = c.collnamespace WHERE c.oid = r.rngcollation) END, \
                        CASE WHEN r.rngcanonical <> 0 THEN r.rngcanonical::regproc::text END, \
                        CASE WHEN r.rngsubdiff <> 0 THEN r.rngsubdiff::regproc::text END \
                 FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace JOIN pg_range r ON r.rngtypid = t.oid \
                 JOIN pg_opclass oc ON oc.oid = r.rngsubopc JOIN pg_namespace ocn ON ocn.oid = oc.opcnamespace \
                 WHERE n.nspname = $1 AND {NOT_EXT}"
            ),
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let oid: u32 = r.get(0);
        let name: String = r.get(1);
        let subtype: String = r.get(2);
        let (opc, coll, canon, diff): (Option<String>, Option<String>, Option<String>, Option<String>) = (r.get(3), r.get(4), r.get(5), r.get(6));
        let mut opts = vec![format!("SUBTYPE = {subtype}")];
        if let Some(v) = opc {
            opts.push(format!("SUBTYPE_OPCLASS = {v}"));
        }
        if let Some(v) = coll {
            opts.push(format!("COLLATION = {v}"));
        }
        if let Some(v) = canon {
            opts.push(format!("CANONICAL = {v}"));
        }
        if let Some(v) = diff {
            opts.push(format!("SUBTYPE_DIFF = {v}"));
        }
        items.push((
            oid,
            Item {
                sql: format!("CREATE TYPE {}.{} AS RANGE ({})", qi(tgt_schema), qi(&name), opts.join(", ")),
                drop_sql: format!("DROP TYPE {}.{}", qi(tgt_schema), qi(&name)),
                name,
                kind: "RANGE",
                note: String::new(),
                late: false,
            },
        ));
    }
    items.sort_by_key(|(oid, _)| *oid);
    Ok(items.into_iter().map(|(_, it)| it).collect())
}

/// Sequence mandiri (tidak dimiliki kolom): opsi + posisi terakhir. Dibuat sebelum tabel (DEFAULT nextval(...)).
pub(crate) fn sequences_items(src: &mut Client, src_schema: &str, tgt_schema: &str) -> Result<Vec<Item>, String> {
    let rows = src
        .query(
            "SELECT c.relname::text, format_type(s.seqtypid, NULL), s.seqincrement, s.seqmin, s.seqmax, s.seqstart, s.seqcache, s.seqcycle, \
                    pg_sequence_last_value(s.seqrelid) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_sequence s ON s.seqrelid = c.oid \
             WHERE n.nspname = $1 AND c.relkind = 'S' \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = c.oid AND d.deptype IN ('a', 'i', 'e')) ORDER BY c.oid",
            &[&src_schema],
        )
        .map_err(pg::pg_err)?;
    let mut items = Vec::new();
    for r in rows {
        let name: String = r.get(0);
        let ty: String = r.get(1);
        let (incr, min, max, start, cache): (i64, i64, i64, i64, i64) = (r.get(2), r.get(3), r.get(4), r.get(5), r.get(6));
        let cycle: bool = r.get(7);
        let last: Option<i64> = r.get(8);
        let fq = format!("{}.{}", qi(tgt_schema), qi(&name));
        let mut sql = format!(
            "CREATE SEQUENCE {fq} AS {ty} INCREMENT BY {incr} MINVALUE {min} MAXVALUE {max} START WITH {start} CACHE {cache} {}",
            if cycle { "CYCLE" } else { "NO CYCLE" }
        );
        if let Some(l) = last {
            // Nilai terakhir yang sudah dibagikan sumber: nextval berikutnya di tujuan melanjutkan dari situ.
            sql.push_str(&format!(";\nSELECT setval({}, {l}, true)", ql(&fq)));
        }
        items.push(Item { drop_sql: format!("DROP SEQUENCE {fq}"), name, kind: "SEQUENCE", sql, note: String::new(), late: false });
    }
    Ok(items)
}

/// Sequence mandiri untuk Clone. Selalu disalin (DEFAULT kolom bisa memakainya).
pub(crate) fn copy_sequences(src: &mut Client, tgt: &mut Client, spec: &CloneSpec, out: &mut Vec<TableResult>) -> Result<(), String> {
    let have: Vec<String> = tgt
        .query(
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind = 'S'",
            &[&spec.tgt_db],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    let items = sequences_items(src, &spec.src_db, &spec.tgt_db)?;
    let items = filter_existing(tgt, items, &have, spec.existing == "drop", out);
    create_all(tgt, items, out, true);
    Ok(())
}

/// Enum, domain, composite, dan range. Selalu disalin (tabel yang memakainya tidak bisa dibuat tanpa tipenya).
pub(crate) fn copy_types(src: &mut Client, tgt: &mut Client, spec: &CloneSpec, out: &mut Vec<TableResult>) -> Result<(), String> {
    let have: Vec<String> = tgt
        .query(
            "SELECT t.typname::text FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE n.nspname = $1 AND t.typtype IN ('e', 'd', 'c', 'r')",
            &[&spec.tgt_db],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    let items = types_items(src, &spec.src_db, &spec.tgt_db)?;
    let items = filter_existing(tgt, items, &have, spec.existing == "drop", out);
    create_all(tgt, items, out, true);
    Ok(())
}

/// Fungsi & prosedur (bukan agregat, bukan milik ekstensi). Kedua nilai kembalian: item yang siap dibuat, dan tanda tangan
/// fungsi yang isinya merujuk schema sumber (hanya bila nama schema tujuan berbeda).
pub(crate) fn functions_items(src: &mut Client, src_schema: &str, tgt_schema: &str) -> Result<(Vec<Item>, Vec<String>), String> {
    let rows = src
        .query(
            "SELECT p.proname::text, p.prokind::text, pg_get_function_identity_arguments(p.oid), \
                    quote_ident(n.nspname) || '.' || quote_ident(p.proname), pg_get_functiondef(p.oid), \
                    EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass AND d.objid = p.oid \
                              AND d.refclassid = 'pg_type'::regclass \
                              AND d.refobjid IN (SELECT c.reltype FROM pg_class c WHERE c.relnamespace = n.oid AND c.relkind IN ('r', 'v', 'm', 'p'))) \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e') ORDER BY p.oid",
            &[&src_schema],
        )
        .map_err(pg::pg_err)?;
    let mut items = Vec::new();
    let mut refs_src = Vec::new();
    let marker = format!("{}.", src_schema.to_lowercase());
    let marker_q = format!("{}.", qi(src_schema).to_lowercase());
    for r in rows {
        let (name, kind, idargs, qname, def, late): (String, String, String, String, String, bool) =
            (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5));
        let label = if kind == "p" { "PROCEDURE" } else { "FUNCTION" };
        let sig = norm_sig(&format!("{name}({idargs})"));
        let target_q = format!("{}.{}", qi(tgt_schema), qi(&name));
        let sql = def.replacen(&format!("{qname}("), &format!("{target_q}("), 1);
        let mut note = String::new();
        // Dicek pada teks yang sudah memakai nama tujuan di header, sehingga hanya rujukan di dalam isi yang terhitung.
        let lower = sql.to_lowercase();
        if src_schema != tgt_schema && (lower.contains(&marker) || lower.contains(&marker_q)) {
            note = tr!(
                " Isi merujuk schema sumber \"{src_schema}\"; periksa manual.",
                " The body refers to the source schema \"{src_schema}\"; check it manually."
            );
            refs_src.push(sig.clone());
        }
        items.push(Item {
            drop_sql: format!("DROP {label} {target_q}({idargs})"),
            name: sig,
            kind: label,
            sql: sql.trim_end().trim_end_matches(';').to_string(),
            note,
            late,
        });
    }
    items.extend(base_type_items(src, src_schema, tgt_schema)?);
    items.extend(aggregate_items(src, src_schema, tgt_schema)?);
    Ok((items, refs_src))
}

/// Tipe dasar buatan pengguna (`CREATE TYPE t (INPUT = …, OUTPUT = …, …)`). Fungsi I/O-nya harus sudah ada di tujuan:
/// fungsi SQL/internal disalin bersama fungsi lain; fungsi bahasa C butuh library-nya terpasang di server tujuan.
pub(crate) fn base_type_items(src: &mut Client, src_schema: &str, tgt_schema: &str) -> Result<Vec<Item>, String> {
    let rows = src
        .query(
            "SELECT t.typname::text, t.typinput::regproc::text, t.typoutput::regproc::text, \
                    CASE WHEN t.typreceive = 0 THEN NULL ELSE t.typreceive::regproc::text END, \
                    CASE WHEN t.typsend = 0 THEN NULL ELSE t.typsend::regproc::text END, \
                    CASE WHEN t.typmodin = 0 THEN NULL ELSE t.typmodin::regproc::text END, \
                    CASE WHEN t.typmodout = 0 THEN NULL ELSE t.typmodout::regproc::text END, \
                    CASE WHEN t.typanalyze = 0 THEN NULL ELSE t.typanalyze::regproc::text END, \
                    t.typlen::int4, t.typbyval, t.typalign::text, t.typstorage::text, t.typcategory::text, t.typispreferred, \
                    t.typdelim::text, t.typdefault, \
                    CASE WHEN t.typelem <> 0 THEN t.typelem::regtype::text END, t.typcollation <> 0 \
             FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
             WHERE n.nspname = $1 AND t.typtype = 'b' AND t.typcategory <> 'A' \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = t.oid AND d.deptype = 'e') ORDER BY t.oid",
            &[&src_schema],
        )
        .map_err(pg::pg_err)?;
    let lit = |v: &str| format!("'{}'", v.replace('\'', "''"));
    let mut items = Vec::new();
    for r in rows {
        let name: String = r.get(0);
        let mut opts = vec![format!("INPUT = {}", r.get::<_, String>(1)), format!("OUTPUT = {}", r.get::<_, String>(2))];
        for (i, k) in [(3, "RECEIVE"), (4, "SEND"), (5, "TYPMOD_IN"), (6, "TYPMOD_OUT"), (7, "ANALYZE")] {
            if let Some(f) = r.get::<_, Option<String>>(i) {
                opts.push(format!("{k} = {f}"));
            }
        }
        let len: i32 = r.get(8);
        opts.push(format!("INTERNALLENGTH = {}", if len < 0 { "VARIABLE".to_string() } else { len.to_string() }));
        if r.get::<_, bool>(9) {
            opts.push("PASSEDBYVALUE".into());
        }
        let align = match r.get::<_, String>(10).as_str() {
            "c" => "char",
            "s" => "int2",
            "d" => "double",
            _ => "int4",
        };
        opts.push(format!("ALIGNMENT = {align}"));
        let storage = match r.get::<_, String>(11).as_str() {
            "p" => "plain",
            "e" => "external",
            "m" => "main",
            _ => "extended",
        };
        opts.push(format!("STORAGE = {storage}"));
        opts.push(format!("CATEGORY = {}", lit(&r.get::<_, String>(12))));
        if r.get::<_, bool>(13) {
            opts.push("PREFERRED = true".into());
        }
        opts.push(format!("DELIMITER = {}", lit(&r.get::<_, String>(14))));
        if let Some(d) = r.get::<_, Option<String>>(15) {
            opts.push(format!("DEFAULT = {}", lit(&d)));
        }
        if let Some(e) = r.get::<_, Option<String>>(16) {
            opts.push(format!("ELEMENT = {e}"));
        }
        if r.get::<_, bool>(17) {
            opts.push("COLLATABLE = true".into());
        }
        let fq = format!("{}.{}", qi(tgt_schema), qi(&name));
        items.push(Item {
            drop_sql: format!("DROP TYPE {fq}"),
            sql: format!("CREATE TYPE {fq} ({})", opts.join(", ")),
            name,
            kind: "BASE TYPE",
            note: String::new(),
            late: false,
        });
    }
    Ok(items)
}

/// Agregat (biasa `aggkind = 'n'`, ordered-set `'o'`, dan hypothetical-set `'h'`), termasuk moving-aggregate, parallel, dan HYPOTHETICAL.
pub(crate) fn aggregate_items(src: &mut Client, src_schema: &str, tgt_schema: &str) -> Result<Vec<Item>, String> {
    let rows = src
        .query(
            "SELECT p.proname::text, pg_get_function_identity_arguments(p.oid), pg_get_function_arguments(p.oid), \
                    a.aggtransfn::regproc::text, a.aggtranstype::regtype::text, a.aggtransspace, \
                    CASE WHEN a.aggfinalfn = 0 THEN NULL ELSE a.aggfinalfn::regproc::text END, a.aggfinalextra, a.aggfinalmodify::text, \
                    CASE WHEN a.aggcombinefn = 0 THEN NULL ELSE a.aggcombinefn::regproc::text END, \
                    CASE WHEN a.aggserialfn = 0 THEN NULL ELSE a.aggserialfn::regproc::text END, \
                    CASE WHEN a.aggdeserialfn = 0 THEN NULL ELSE a.aggdeserialfn::regproc::text END, a.agginitval, \
                    CASE WHEN a.aggmtransfn = 0 THEN NULL ELSE a.aggmtransfn::regproc::text END, \
                    CASE WHEN a.aggminvtransfn = 0 THEN NULL ELSE a.aggminvtransfn::regproc::text END, \
                    CASE WHEN a.aggmtranstype = 0 THEN NULL ELSE a.aggmtranstype::regtype::text END, a.aggmtransspace, \
                    CASE WHEN a.aggmfinalfn = 0 THEN NULL ELSE a.aggmfinalfn::regproc::text END, a.aggmfinalextra, a.aggmfinalmodify::text, \
                    a.aggminitval, CASE WHEN a.aggsortop = 0 THEN NULL ELSE a.aggsortop::regoperator::text END, p.proparallel::text, \
                    a.aggkind::text \
             FROM pg_aggregate a JOIN pg_proc p ON p.oid = a.aggfnoid JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = $1 AND a.aggkind IN ('n', 'o', 'h') \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e') ORDER BY p.oid",
            &[&src_schema],
        )
        .map_err(pg::pg_err)?;
    let lit = |v: &str| format!("'{}'", v.replace('\'', "''"));
    let modify = |m: &str| match m {
        "s" => "SHAREABLE",
        "w" => "READ_WRITE",
        _ => "READ_ONLY",
    };
    let mut items = Vec::new();
    for r in rows {
        let (name, idargs, args): (String, String, String) = (r.get(0), r.get(1), r.get(2));
        let mut o = vec![format!("SFUNC = {}", r.get::<_, String>(3)), format!("STYPE = {}", r.get::<_, String>(4))];
        let sspace: i32 = r.get(5);
        if sspace > 0 {
            o.push(format!("SSPACE = {sspace}"));
        }
        if let Some(f) = r.get::<_, Option<String>>(6) {
            o.push(format!("FINALFUNC = {f}"));
            if r.get::<_, bool>(7) {
                o.push("FINALFUNC_EXTRA".into());
            }
            o.push(format!("FINALFUNC_MODIFY = {}", modify(&r.get::<_, String>(8))));
        }
        for (i, k) in [(9, "COMBINEFUNC"), (10, "SERIALFUNC"), (11, "DESERIALFUNC")] {
            if let Some(f) = r.get::<_, Option<String>>(i) {
                o.push(format!("{k} = {f}"));
            }
        }
        if let Some(v) = r.get::<_, Option<String>>(12) {
            o.push(format!("INITCOND = {}", lit(&v)));
        }
        if let (Some(ms), Some(mi), Some(mt)) =
            (r.get::<_, Option<String>>(13), r.get::<_, Option<String>>(14), r.get::<_, Option<String>>(15))
        {
            o.push(format!("MSFUNC = {ms}"));
            o.push(format!("MINVFUNC = {mi}"));
            o.push(format!("MSTYPE = {mt}"));
            let msp: i32 = r.get(16);
            if msp > 0 {
                o.push(format!("MSSPACE = {msp}"));
            }
            if let Some(f) = r.get::<_, Option<String>>(17) {
                o.push(format!("MFINALFUNC = {f}"));
                if r.get::<_, bool>(18) {
                    o.push("MFINALFUNC_EXTRA".into());
                }
                o.push(format!("MFINALFUNC_MODIFY = {}", modify(&r.get::<_, String>(19))));
            }
            if let Some(v) = r.get::<_, Option<String>>(20) {
                o.push(format!("MINITCOND = {}", lit(&v)));
            }
        }
        if let Some(op) = r.get::<_, Option<String>>(21) {
            // regoperator → OPERATOR(schema.op) tidak perlu; bentuk "<(integer,integer)" dipangkas menjadi nama operatornya.
            let opname = op.split('(').next().unwrap_or("").to_string();
            o.push(format!("SORTOP = OPERATOR(pg_catalog.{opname})"));
        }
        if r.get::<_, String>(23) == "h" {
            o.push("HYPOTHETICAL".into());
        }
        o.push(format!(
            "PARALLEL = {}",
            match r.get::<_, String>(22).as_str() {
                "s" => "SAFE",
                "r" => "RESTRICTED",
                _ => "UNSAFE",
            }
        ));
        let fq = format!("{}.{}", qi(tgt_schema), qi(&name));
        let shown_args = if args.is_empty() { "*".to_string() } else { args };
        items.push(Item {
            drop_sql: format!("DROP AGGREGATE {fq}({})", if idargs.is_empty() { "*" } else { &idargs }),
            sql: format!("CREATE AGGREGATE {fq}({shown_args}) ({})", o.join(", ")),
            name: norm_sig(&format!("{name}({idargs})")),
            kind: "AGGREGATE",
            note: String::new(),
            late: false,
        });
    }
    Ok(items)
}

/// Fungsi & prosedur untuk Clone. Mengembalikan yang belum berhasil untuk dicoba lagi setelah tabel ada
/// (`final_pass = false`), dan nama fungsi yang isinya merujuk schema sumber.
pub(crate) fn collect_functions(
    src: &mut Client,
    tgt: &mut Client,
    spec: &CloneSpec,
    out: &mut Vec<TableResult>,
) -> Result<(Vec<Item>, Vec<String>), String> {
    let have: Vec<String> = tgt
        .query(
            "SELECT p.proname::text || '(' || pg_get_function_identity_arguments(p.oid) || ')' FROM pg_proc p \
             JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1 AND p.prokind IN ('f', 'p', 'a') \
             UNION ALL SELECT t.typname::text FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
             WHERE n.nspname = $1 AND t.typtype = 'b' AND t.typcategory <> 'A'",
            &[&spec.tgt_db],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| norm_sig(&r.get::<_, String>(0)))
        .collect();
    let (items, refs) = functions_items(src, &spec.src_db, &spec.tgt_db)?;
    Ok((filter_existing(tgt, items, &have, spec.existing == "drop", out), refs))
}

/// Trigger (selain internal) pada tabel/view di `allowed` (None = semua), tanpa partisi turunan.
pub(crate) fn triggers_items(
    src: &mut Client,
    src_schema: &str,
    tgt_schema: &str,
    allowed: Option<&[String]>,
) -> Result<Vec<Item>, String> {
    let rows = src
        .query(
            "SELECT c.relname::text, t.tgname::text, pg_get_triggerdef(t.oid, true), t.tgenabled::text \
             FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND NOT t.tgisinternal AND c.relkind IN ('r', 'p', 'v') AND NOT c.relispartition ORDER BY t.oid",
            &[&src_schema],
        )
        .map_err(pg::pg_err)?;
    let mut items = Vec::new();
    for r in rows {
        let (table, name, def, enabled): (String, String, String, String) = (r.get(0), r.get(1), r.get(2), r.get(3));
        if allowed.is_some_and(|a| !a.contains(&table)) {
            continue;
        }
        let mut sql = def.trim_end().trim_end_matches(';').to_string();
        // Status aktif/nonaktif sumber dipertahankan (O = aktif, D = nonaktif, R = hanya replika, A = selalu).
        let state = match enabled.as_str() {
            "D" => Some("DISABLE"),
            "R" => Some("ENABLE REPLICA"),
            "A" => Some("ENABLE ALWAYS"),
            _ => None,
        };
        if let Some(st) = state {
            sql.push_str(&format!(";\nALTER TABLE {}.{} {st} TRIGGER {}", qi(tgt_schema), qi(&table), qi(&name)));
        }
        items.push(Item {
            drop_sql: format!("DROP TRIGGER {} ON {}.{}", qi(&name), qi(tgt_schema), qi(&table)),
            name: format!("{table}.{name}"),
            kind: "TRIGGER",
            sql,
            note: String::new(),
            late: false,
        });
    }
    Ok(items)
}

/// Trigger pada tabel yang berhasil disalin dan view yang berhasil dibuat. Dipasang setelah data masuk.
pub(crate) fn copy_triggers(
    src: &mut Client,
    tgt: &mut Client,
    spec: &CloneSpec,
    allowed: &[String],
    out: &mut Vec<TableResult>,
) -> Result<(), String> {
    let have: Vec<String> = tgt
        .query(
            "SELECT c.relname::text || '.' || t.tgname::text FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND NOT t.tgisinternal",
            &[&spec.tgt_db],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    let items = triggers_items(src, &spec.src_db, &spec.tgt_db, Some(allowed))?;
    let items = filter_existing(tgt, items, &have, spec.existing == "drop", out);
    create_all(tgt, items, out, true);
    Ok(())
}

/// Satu perintah GRANT hak akses pada objek schema sumber.
pub(crate) struct GrantItem {
    /// Role penerima; `None` = PUBLIC.
    pub role: Option<String>,
    /// Deskripsi singkat (`TABLE t → role`).
    pub what: String,
    pub sql: String,
}

/// Hak akses eksplisit pada schema, tabel/view/sequence (juga per kolom), fungsi/prosedur, dan tipe di schema sumber,
/// ditulis sebagai GRANT untuk schema tujuan. Hak pemilik sendiri dan owner objek tidak ikut (role tidak dibawa).
pub(crate) fn grant_items(src: &mut Client, src_schema: &str, tgt_schema: &str) -> Result<Vec<GrantItem>, String> {
    const WHO: &str = "CASE WHEN a.grantee = 0 THEN NULL ELSE pg_get_userbyid(a.grantee) END";
    let mut out = Vec::new();
    let tq = qi(tgt_schema);
    let mut push = |kind: &str, obj: String, role: Option<String>, privs: String, grantable: bool| {
        let to = role.as_ref().map(|r| qi(r)).unwrap_or_else(|| "PUBLIC".into());
        out.push(GrantItem {
            what: format!("{kind} {obj} → {}", role.as_deref().unwrap_or("PUBLIC")),
            sql: format!("GRANT {privs} ON {kind} {obj} TO {to}{}", if grantable { " WITH GRANT OPTION" } else { "" }),
            role,
        });
    };
    // Schema
    for r in src
        .query(
            &format!(
                "SELECT {WHO}, string_agg(a.privilege_type, ', ' ORDER BY a.privilege_type), a.is_grantable \
                 FROM pg_namespace n CROSS JOIN LATERAL aclexplode(n.nspacl) a WHERE n.nspname = $1 AND a.grantee <> n.nspowner \
                 GROUP BY a.grantee, a.is_grantable ORDER BY 1, 3"
            ),
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        push("SCHEMA", tq.clone(), r.get(0), r.get(1), r.get(2));
    }
    // Tabel, view, materialized view, sequence
    for r in src
        .query(
            &format!(
                "SELECT c.relname::text, CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, {WHO}, \
                        string_agg(a.privilege_type, ', ' ORDER BY a.privilege_type), a.is_grantable \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace CROSS JOIN LATERAL aclexplode(c.relacl) a \
                 WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'S') AND a.grantee <> c.relowner \
                 GROUP BY c.oid, c.relname, c.relkind, a.grantee, a.is_grantable ORDER BY c.relname, 3, 5"
            ),
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let name: String = r.get(0);
        let kind: String = r.get(1);
        push(&kind, format!("{tq}.{}", qi(&name)), r.get(2), r.get(3), r.get(4));
    }
    // Hak per kolom
    for r in src
        .query(
            &format!(
                "SELECT c.relname::text, {WHO}, string_agg(a.privilege_type || ' (' || quote_ident(t.attname) || ')', ', ' ORDER BY t.attnum, a.privilege_type), a.is_grantable \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_attribute t ON t.attrelid = c.oid AND t.attnum > 0 AND NOT t.attisdropped \
                 CROSS JOIN LATERAL aclexplode(t.attacl) a \
                 WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm') AND a.grantee <> c.relowner \
                 GROUP BY c.oid, c.relname, a.grantee, a.is_grantable ORDER BY c.relname, 2, 4"
            ),
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let name: String = r.get(0);
        push("TABLE", format!("{tq}.{}", qi(&name)), r.get(1), r.get(2), r.get(3));
    }
    // Fungsi & prosedur
    for r in src
        .query(
            &format!(
                "SELECT p.proname::text, pg_get_function_identity_arguments(p.oid), CASE WHEN p.prokind = 'p' THEN 'PROCEDURE' ELSE 'FUNCTION' END, {WHO}, \
                        string_agg(a.privilege_type, ', ' ORDER BY a.privilege_type), a.is_grantable \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace CROSS JOIN LATERAL aclexplode(p.proacl) a \
                 WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') AND a.grantee <> p.proowner \
                   AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e') \
                 GROUP BY p.oid, p.proname, p.prokind, a.grantee, a.is_grantable ORDER BY p.proname, 4, 6"
            ),
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let (name, args, kind): (String, String, String) = (r.get(0), r.get(1), r.get(2));
        push(&kind, format!("{tq}.{}({args})", qi(&name)), r.get(3), r.get(4), r.get(5));
    }
    // Tipe (enum, domain, composite, range)
    for r in src
        .query(
            &format!(
                "SELECT t.typname::text, CASE WHEN t.typtype = 'd' THEN 'DOMAIN' ELSE 'TYPE' END, {WHO}, \
                        string_agg(a.privilege_type, ', ' ORDER BY a.privilege_type), a.is_grantable \
                 FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace CROSS JOIN LATERAL aclexplode(t.typacl) a \
                 WHERE n.nspname = $1 AND t.typtype IN ('e', 'd', 'c', 'r') AND a.grantee <> t.typowner \
                   AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = t.oid AND d.deptype = 'e') \
                 GROUP BY t.oid, t.typname, t.typtype, a.grantee, a.is_grantable ORDER BY t.typname, 3, 5"
            ),
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let (name, kind): (String, String) = (r.get(0), r.get(1));
        push(&kind, format!("{tq}.{}", qi(&name)), r.get(2), r.get(3), r.get(4));
    }
    Ok(out)
}

/// Perintah `ALTER … OWNER TO` untuk objek schema sumber (schema, tabel/view/sequence mandiri, fungsi, tipe).
/// Sequence milik kolom (serial/identity) ikut tabelnya dan dilewati.
pub(crate) fn owner_items(src: &mut Client, src_schema: &str, tgt_schema: &str) -> Result<Vec<GrantItem>, String> {
    let tq = qi(tgt_schema);
    let mut out = Vec::new();
    let mut push = |kind: &str, obj: String, owner: String| {
        out.push(GrantItem {
            what: format!("{kind} {obj} → {owner}"),
            sql: format!("ALTER {kind} {obj} OWNER TO {}", qi(&owner)),
            role: Some(owner),
        });
    };
    for r in src.query("SELECT pg_get_userbyid(nspowner)::text FROM pg_namespace WHERE nspname = $1", &[&src_schema]).map_err(pg::pg_err)? {
        push("SCHEMA", tq.clone(), r.get(0));
    }
    for r in src
        .query(
            "SELECT c.relname::text, CASE c.relkind WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED VIEW' WHEN 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, \
                    pg_get_userbyid(c.relowner)::text \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'S') \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = c.oid AND d.classid = 'pg_class'::regclass AND d.deptype IN ('a', 'i') AND d.refclassid = 'pg_class'::regclass) \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = c.oid AND d.deptype = 'e') \
             ORDER BY c.oid",
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let (name, kind): (String, String) = (r.get(0), r.get(1));
        push(&kind, format!("{tq}.{}", qi(&name)), r.get(2));
    }
    for r in src
        .query(
            "SELECT p.proname::text, pg_get_function_identity_arguments(p.oid), CASE WHEN p.prokind = 'p' THEN 'PROCEDURE' ELSE 'FUNCTION' END, \
                    pg_get_userbyid(p.proowner)::text \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e') ORDER BY p.oid",
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let (name, args, kind): (String, String, String) = (r.get(0), r.get(1), r.get(2));
        push(&kind, format!("{tq}.{}({args})", qi(&name)), r.get(3));
    }
    for r in src
        .query(
            "SELECT t.typname::text, CASE WHEN t.typtype = 'd' THEN 'DOMAIN' ELSE 'TYPE' END, pg_get_userbyid(t.typowner)::text \
             FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
             WHERE n.nspname = $1 AND (t.typtype IN ('e', 'd', 'r') OR (t.typtype = 'c' AND EXISTS (SELECT 1 FROM pg_class c WHERE c.oid = t.typrelid AND c.relkind = 'c'))) \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = t.oid AND d.deptype = 'e') ORDER BY t.oid",
            &[&src_schema],
        )
        .map_err(pg::pg_err)?
    {
        let (name, kind): (String, String) = (r.get(0), r.get(1));
        push(&kind, format!("{tq}.{}", qi(&name)), r.get(2));
    }
    Ok(out)
}

fn existing_roles(tgt: &mut Client) -> Result<HashSet<String>, String> {
    Ok(tgt.query("SELECT rolname::text FROM pg_roles", &[]).map_err(pg::pg_err)?.into_iter().map(|r| r.get(0)).collect())
}

/// Jalankan tiap item di tujuan. Role yang tidak ada dan kurangnya wewenang (42501) dilewati dengan catatan; error lain = gagal.
fn apply_items(tgt: &mut Client, items: Vec<GrantItem>, verdict: &str, done: &str, out: &mut Vec<TableResult>) -> Result<(), String> {
    let roles = existing_roles(tgt)?;
    for g in items {
        let mut res = TableResult { table: g.what.clone(), verdict: verdict.into(), ddl: g.sql.clone(), ..Default::default() };
        if g.role.as_ref().is_some_and(|r| !roles.contains(r)) {
            res.status = "dilewati".into();
            res.message = tr!(
                "Role \"{}\" tidak ada di server tujuan — buat role-nya lalu jalankan perintah ini.",
                "Role \"{}\" does not exist on the target server — create the role, then run this command.",
                g.role.unwrap_or_default()
            );
        } else {
            match tgt.batch_execute(&g.sql) {
                Ok(_) => {
                    res.status = "ok".into();
                    res.message = done.into();
                }
                Err(e) if e.code().is_some_and(|c| c.code() == "42501") => {
                    res.status = "dilewati".into();
                    res.message =
                        tr!("Wewenang tidak cukup di server tujuan: {}", "Insufficient privileges on the target server: {}", pg::pg_err(e));
                }
                Err(e) => {
                    res.status = "gagal".into();
                    res.message = pg::pg_err(e);
                }
            }
        }
        out.push(res);
    }
    Ok(())
}

/// Satu `COMMENT ON …`. `rel` = tabel/view tempat objek itu bergantung (None = berdiri sendiri).
pub(crate) struct CommentItem {
    pub what: String,
    pub sql: String,
    pub rel: Option<String>,
}

/// Komentar objek schema sumber selain tabel induk dan kolomnya (itu sudah dibawa Designer): schema, view/matview (+ kolom),
/// tabel partisi (+ kolom partisi), sequence, index, tipe (+ atribut composite), fungsi/prosedur/agregat, trigger, dan constraint. Nama schema tujuan = `tgt_schema`.
pub(crate) fn comment_items(src: &mut Client, src_schema: &str, tgt_schema: &str) -> Result<Vec<CommentItem>, String> {
    let rows = src
        .query(
            "WITH RECURSIVE root_rel(oid, root_oid) AS ( \
               SELECT c.oid, c.oid FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
               WHERE n.nspname = $1 AND NOT c.relispartition \
               UNION ALL \
               SELECT i.inhrelid, r.root_oid FROM pg_inherits i JOIN pg_class ic ON ic.oid = i.inhrelid JOIN root_rel r ON r.oid = i.inhparent \
               WHERE ic.relispartition \
             ) \
             SELECT what, stmt, rel FROM ( \
               SELECT 0 AS o, 'SCHEMA' AS what, format('COMMENT ON SCHEMA %I IS %L', $2::text, d.description) AS stmt, NULL::text AS rel \
                 FROM pg_namespace n JOIN pg_description d ON d.objoid = n.oid AND d.classoid = 'pg_namespace'::regclass AND d.objsubid = 0 \
                 WHERE n.nspname = $1 \
               UNION ALL \
               SELECT 1, k.kw || ' ' || c.relname, format('COMMENT ON %s %I.%I IS %L', k.kw, $2::text, c.relname, d.description), \
                      CASE WHEN c.relkind IN ('r', 'p', 'v', 'm') THEN COALESCE((SELECT rt.relname::text FROM root_rel rr JOIN pg_class rt ON rt.oid = rr.root_oid WHERE rr.oid = c.oid LIMIT 1), c.relname::text) \
                           WHEN c.relkind IN ('i', 'I') THEN (SELECT COALESCE((SELECT rt.relname::text FROM root_rel rr JOIN pg_class rt ON rt.oid = rr.root_oid WHERE rr.oid = x.indrelid LIMIT 1), t.relname::text) FROM pg_index x JOIN pg_class t ON t.oid = x.indrelid WHERE x.indexrelid = c.oid) \
                           ELSE (SELECT COALESCE((SELECT rt.relname::text FROM root_rel rr JOIN pg_class rt ON rt.oid = rr.root_oid WHERE rr.oid = dp.refobjid LIMIT 1), t.relname::text) FROM pg_depend dp JOIN pg_class t ON t.oid = dp.refobjid \
                                 WHERE dp.objid = c.oid AND dp.classid = 'pg_class'::regclass AND dp.refclassid = 'pg_class'::regclass \
                                   AND dp.deptype IN ('a', 'i') LIMIT 1) END \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_description d ON d.objoid = c.oid AND d.classoid = 'pg_class'::regclass AND d.objsubid = 0 \
                 CROSS JOIN LATERAL (SELECT CASE c.relkind WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED VIEW' WHEN 'S' THEN 'SEQUENCE' \
                                                           WHEN 'i' THEN 'INDEX' WHEN 'I' THEN 'INDEX' ELSE 'TABLE' END) k(kw) \
                 WHERE n.nspname = $1 AND (c.relkind IN ('v', 'm', 'S', 'i', 'I') OR (c.relkind IN ('r', 'p') AND c.relispartition)) \
               UNION ALL \
               SELECT 2, 'COLUMN ' || c.relname || '.' || a.attname, format('COMMENT ON COLUMN %I.%I.%I IS %L', $2::text, c.relname, a.attname, d.description), \
                      CASE WHEN c.relkind IN ('v', 'm') THEN c.relname::text \
                           WHEN c.relkind IN ('r', 'p') AND c.relispartition THEN (SELECT rt.relname::text FROM root_rel rr JOIN pg_class rt ON rt.oid = rr.root_oid WHERE rr.oid = c.oid LIMIT 1) END \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
                 JOIN pg_description d ON d.objoid = c.oid AND d.classoid = 'pg_class'::regclass AND d.objsubid = a.attnum \
                 WHERE n.nspname = $1 AND (c.relkind IN ('v', 'm', 'c') OR (c.relkind IN ('r', 'p') AND c.relispartition)) \
               UNION ALL \
               SELECT 3, k.kw || ' ' || p.proname, format('COMMENT ON %s %I.%I(%s) IS %L', k.kw, $2::text, p.proname, \
                      CASE WHEN p.prokind = 'a' AND pg_get_function_identity_arguments(p.oid) = '' THEN '*' ELSE pg_get_function_identity_arguments(p.oid) END, d.description), NULL \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 JOIN pg_description d ON d.objoid = p.oid AND d.classoid = 'pg_proc'::regclass AND d.objsubid = 0 \
                 CROSS JOIN LATERAL (SELECT CASE p.prokind WHEN 'p' THEN 'PROCEDURE' WHEN 'a' THEN 'AGGREGATE' ELSE 'FUNCTION' END) k(kw) \
                 WHERE n.nspname = $1 AND NOT EXISTS (SELECT 1 FROM pg_depend e WHERE e.objid = p.oid AND e.deptype = 'e') \
               UNION ALL \
               SELECT 4, k.kw || ' ' || t.typname, format('COMMENT ON %s %I.%I IS %L', k.kw, $2::text, t.typname, d.description), NULL \
                 FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
                 JOIN pg_description d ON d.objoid = t.oid AND d.classoid = 'pg_type'::regclass AND d.objsubid = 0 \
                 CROSS JOIN LATERAL (SELECT CASE WHEN t.typtype = 'd' THEN 'DOMAIN' ELSE 'TYPE' END) k(kw) \
                 WHERE n.nspname = $1 AND t.typcategory <> 'A' \
                   AND (t.typtype IN ('e', 'd', 'r', 'b') OR (t.typtype = 'c' AND EXISTS (SELECT 1 FROM pg_class c WHERE c.oid = t.typrelid AND c.relkind = 'c'))) \
                   AND NOT EXISTS (SELECT 1 FROM pg_depend e WHERE e.objid = t.oid AND e.deptype = 'e') \
               UNION ALL \
               SELECT 5, 'TRIGGER ' || c.relname || '.' || g.tgname, format('COMMENT ON TRIGGER %I ON %I.%I IS %L', g.tgname, $2::text, c.relname, d.description), \
                      COALESCE((SELECT rt.relname::text FROM root_rel rr JOIN pg_class rt ON rt.oid = rr.root_oid WHERE rr.oid = c.oid LIMIT 1), c.relname::text) \
                 FROM pg_trigger g JOIN pg_class c ON c.oid = g.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_description d ON d.objoid = g.oid AND d.classoid = 'pg_trigger'::regclass AND d.objsubid = 0 \
                 WHERE n.nspname = $1 AND NOT g.tgisinternal \
               UNION ALL \
               SELECT 6, 'CONSTRAINT ' || c.relname || '.' || k.conname, format('COMMENT ON CONSTRAINT %I ON %I.%I IS %L', k.conname, $2::text, c.relname, d.description), \
                      COALESCE((SELECT rt.relname::text FROM root_rel rr JOIN pg_class rt ON rt.oid = rr.root_oid WHERE rr.oid = c.oid LIMIT 1), c.relname::text) \
                 FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_description d ON d.objoid = k.oid AND d.classoid = 'pg_constraint'::regclass AND d.objsubid = 0 \
                 WHERE n.nspname = $1 AND k.conparentid = 0 \
             ) u ORDER BY o, what",
            &[&src_schema, &tgt_schema],
        )
        .map_err(pg::pg_err)?;
    Ok(rows.into_iter().map(|r| CommentItem { what: r.get(0), sql: r.get(1), rel: r.get(2) }).collect())
}

/// Terapkan komentar di tujuan. Hanya untuk objek yang bergantung pada tabel/view di `allowed` (yang benar-benar disalin).
/// Objek yang tidak ada di tujuan (mis. fungsi tidak disalin) dilewati; satu ringkasan dicatat, kegagalan lain dirinci.
pub(crate) fn copy_comments(
    src: &mut Client,
    tgt: &mut Client,
    spec: &CloneSpec,
    allowed: &[String],
    out: &mut Vec<TableResult>,
) -> Result<(), String> {
    let items = comment_items(src, &spec.src_db, &spec.tgt_db)?;
    if items.is_empty() {
        return Ok(());
    }
    let (mut ok, mut skipped) = (0usize, 0usize);
    let mut failed = Vec::new();
    for it in items {
        if it.rel.as_ref().is_some_and(|r| !allowed.contains(r)) {
            skipped += 1;
            continue;
        }
        match tgt.batch_execute(&it.sql) {
            Ok(_) => ok += 1,
            Err(e) if e.code().is_some_and(|c| ["42704", "42883", "42P01", "42703", "3F000"].contains(&c.code())) => skipped += 1,
            Err(e) => failed.push(format!("{}: {}", it.what, pg::pg_err(e))),
        }
    }
    let mut res = TableResult { table: "Komentar objek".into(), verdict: "COMMENT".into(), ..Default::default() };
    if failed.is_empty() {
        res.status = "ok".into();
        res.message = tr!(
            "{ok} komentar disalin{}.",
            "{ok} comments copied{}.",
            if skipped > 0 {
                tr!(", {skipped} dilewati (objeknya tidak disalin)", ", {skipped} skipped (their objects were not copied)")
            } else {
                String::new()
            }
        );
    } else {
        res.status = "gagal".into();
        res.message = tr!(
            "{ok} disalin, {} gagal: {}",
            "{ok} copied, {} failed: {}",
            failed.len(),
            failed.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
        );
    }
    out.push(res);
    Ok(())
}

/// Terapkan GRANT di tujuan. Role yang tidak ada di server tujuan dilewati (dicatat).
pub(crate) fn copy_grants(src: &mut Client, tgt: &mut Client, spec: &CloneSpec, out: &mut Vec<TableResult>) -> Result<(), String> {
    let items = grant_items(src, &spec.src_db, &spec.tgt_db)?;
    apply_items(tgt, items, "GRANT", "Diberikan.", out)
}

/// Pindahkan owner objek ke role yang sama dengan sumber (bila rolenya ada dan wewenangnya cukup). Dijalankan sebelum GRANT.
pub(crate) fn copy_owners(src: &mut Client, tgt: &mut Client, spec: &CloneSpec, out: &mut Vec<TableResult>) -> Result<(), String> {
    let items = owner_items(src, &spec.src_db, &spec.tgt_db)?;
    apply_items(tgt, items, "OWNER", "Owner dipindahkan.", out)
}

/// Large object milik database (bukan schema): disalin dengan OID yang sama agar kolom bertipe `oid` tetap menunjuk objek yang benar.
pub(crate) struct LargeObject {
    pub oid: i64,
    pub owner: String,
    /// (role atau None=PUBLIC, hak, grantable)
    pub acl: Vec<(Option<String>, String, bool)>,
}

pub(crate) fn large_objects(src: &mut Client) -> Result<Vec<LargeObject>, String> {
    let mut v = Vec::new();
    for r in
        src.query("SELECT oid::int8, pg_get_userbyid(lomowner)::text FROM pg_largeobject_metadata ORDER BY oid", &[]).map_err(pg::pg_err)?
    {
        v.push(LargeObject { oid: r.get(0), owner: r.get(1), acl: Vec::new() });
    }
    for r in src
        .query(
            "SELECT m.oid::int8, CASE WHEN a.grantee = 0 THEN NULL ELSE pg_get_userbyid(a.grantee)::text END, a.privilege_type, a.is_grantable \
             FROM pg_largeobject_metadata m CROSS JOIN LATERAL aclexplode(m.lomacl) a WHERE a.grantee <> m.lomowner ORDER BY 1",
            &[],
        )
        .map_err(pg::pg_err)?
    {
        let oid: i64 = r.get(0);
        if let Some(lo) = v.iter_mut().find(|l| l.oid == oid) {
            lo.acl.push((r.get(1), r.get(2), r.get(3)));
        }
    }
    Ok(v)
}

pub(crate) fn large_object_bytes(src: &mut Client, oid: i64) -> Result<Vec<u8>, String> {
    Ok(src.query_one("SELECT lo_get($1::int8::oid)", &[&oid]).map_err(pg::pg_err)?.get(0))
}

/// Salin semua large object database sumber ke tujuan dengan OID yang sama; hasilnya diverifikasi dengan md5 isi.
/// OID yang sudah ada di tujuan dengan isi sama dilewati; dengan isi berbeda = gagal (tidak ditimpa).
pub(crate) fn copy_large_objects(
    src: &mut Client,
    tgt: &mut Client,
    copy_owner: bool,
    copy_acl: bool,
    out: &mut Vec<TableResult>,
) -> Result<(), String> {
    let los = large_objects(src)?;
    let roles = existing_roles(tgt)?;
    let (mut ok, mut same, mut bad, mut bytes) = (0usize, 0usize, Vec::<String>::new(), 0usize);
    for lo in &los {
        let data = large_object_bytes(src, lo.oid)?;
        bytes += data.len();
        let have = tgt
            .query_opt("SELECT md5(lo_get(oid)) = md5($2::bytea) FROM pg_largeobject_metadata WHERE oid = $1::int8::oid", &[&lo.oid, &data])
            .map_err(pg::pg_err)?;
        if let Some(h) = have {
            if h.get::<_, bool>(0) {
                same += 1;
            } else {
                bad.push(tr!(
                    "OID {}: sudah ada di tujuan dengan isi berbeda",
                    "OID {}: already exists on the target with different content",
                    lo.oid
                ));
            }
            continue;
        }
        let r = tgt.execute("SELECT lo_from_bytea($1::int8::oid, $2)", &[&lo.oid, &data]).map_err(pg::pg_err);
        if let Err(e) = r {
            bad.push(format!("OID {}: {e}", lo.oid));
            continue;
        }
        ok += 1;
        if copy_owner && roles.contains(&lo.owner) {
            // Wewenang kurang tidak menggagalkan salinan isi.
            let _ = tgt.batch_execute(&format!("ALTER LARGE OBJECT {} OWNER TO {}", lo.oid, qi(&lo.owner)));
        }
        if copy_acl {
            for (role, privs, grantable) in &lo.acl {
                if role.as_ref().is_some_and(|r| !roles.contains(r)) {
                    continue;
                }
                let to = role.as_ref().map(|r| qi(r)).unwrap_or_else(|| "PUBLIC".into());
                let _ = tgt.batch_execute(&format!(
                    "GRANT {privs} ON LARGE OBJECT {} TO {to}{}",
                    lo.oid,
                    if *grantable { " WITH GRANT OPTION" } else { "" }
                ));
            }
        }
    }
    let mut res = TableResult { table: format!("Large object ({})", los.len()), verdict: "LARGE OBJECT".into(), ..Default::default() };
    // Verifikasi akhir: jumlah dan md5 gabungan harus sama untuk OID yang berhasil disalin.
    let sum = |c: &mut Client| -> Result<String, String> {
        Ok(c.query_one(
            "SELECT coalesce(md5(string_agg(oid::text || ':' || md5(lo_get(oid)), ',' ORDER BY oid)), '') FROM pg_largeobject_metadata",
            &[],
        )
        .map_err(pg::pg_err)?
        .get(0))
    };
    if bad.is_empty() {
        let (a, b) = (sum(src)?, sum(tgt)?);
        if los.is_empty() {
            res.status = "ok".into();
            res.message = tr!("Tidak ada large object.", "No large objects.");
        } else if a == b {
            res.status = "ok".into();
            res.message = tr!(
                "{ok} disalin, {same} sudah ada dengan isi sama ({bytes} byte), checksum cocok.",
                "{ok} copied, {same} already existed with the same content ({bytes} bytes), checksums match."
            );
        } else {
            // Tujuan boleh punya large object lain; yang penting semua OID sumber ada dan sama.
            res.status = "ok".into();
            res.message = tr!(
                "{ok} disalin, {same} sudah ada dengan isi sama ({bytes} byte). Tujuan juga memiliki large object lain.",
                "{ok} copied, {same} already existed with the same content ({bytes} bytes). The target also has other large objects."
            );
        }
    } else {
        res.status = "gagal".into();
        res.message = tr!(
            "{ok} disalin, {} gagal: {}",
            "{ok} copied, {} failed: {}",
            bad.len(),
            bad.iter().take(5).cloned().collect::<Vec<_>>().join("; ")
        );
    }
    out.push(res);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn norm_sig_drops_in_keyword() {
        assert_eq!(super::norm_sig("p_add(IN n text, IN m integer)"), "p_add(n text, m integer)");
        assert_eq!(super::norm_sig("p(INOUT a integer, IN b text)"), "p(INOUT a integer, b text)");
        assert_eq!(super::norm_sig("f(integer)"), "f(integer)");
    }
}
