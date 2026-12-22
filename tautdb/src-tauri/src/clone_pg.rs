//! Clone satu schema PostgreSQL ke server/schema PostgreSQL lain (alur upgrade versi, mis. 13 → 17).
//!
//! Urutan: CREATE SCHEMA → per tabel (CREATE tanpa FK/index sekunder → salin data + verifikasi checksum
//! → constraint unique/check/exclusion + index sekunder) → semua foreign key (setelah semua data masuk,
//! jadi urutan tabel tidak masalah dan server memvalidasi referensial seluruh data) → view.
//!
//! Definisi constraint dan index diambil apa adanya dari server (`pg_get_constraintdef`, `pg_get_indexdef`),
//! sehingga index non-btree/parsial/berekspresi, DEFERRABLE, dan CHECK ikut terbawa persis.
//! Tipe enum/domain, fungsi/prosedur, agregat, dan trigger disalin lewat `clone_pg_objs`. Hak akses (GRANT)
//! disalin untuk role yang ada di tujuan.

use crate::clone::{emit_table_done, CloneReport, CloneSpec, TableResult};
use crate::clone_pg_objs;
use crate::designer;
use crate::designer_pg;
use crate::driver::pg;
use crate::store::ConnConfig;
use crate::transfer::{self, Issue, Mapping, Progress, TransferSpec};
use postgres::Client;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub(crate) fn qi(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Ganti bagian `ON <tabel sumber> USING` pada hasil `pg_get_indexdef` dengan nama tabel tujuan.
pub(crate) fn retarget_indexdef(def: &str, target_fq: &str) -> Option<String> {
    let on = def.find(" ON ")? + 4;
    let using = def[on..].find(" USING ")? + on;
    Some(format!("{} ON {target_fq}{}", &def[..on - 4], &def[using..]))
}

pub(crate) fn is_numeric_type(t: &str) -> bool {
    let u = t.to_uppercase();
    ["INT", "NUMERIC", "DECIMAL", "REAL", "DOUBLE", "FLOAT"].iter().any(|k| u.contains(k))
}

/// Sequence milik kolom (identity maupun serial) beserta opsi dan posisinya di sumber.
pub(crate) struct SeqInfo {
    pub(crate) col: String,
    pub(crate) incr: i64,
    pub(crate) min: i64,
    pub(crate) max: i64,
    pub(crate) start: i64,
    pub(crate) cycle: bool,
    pub(crate) cache: i64,
    /// Nilai terakhir yang sudah dibagikan sequence sumber (None = belum pernah dipakai).
    pub(crate) last: Option<i64>,
}

pub(crate) fn seq_infos(src: &mut Client, schema: &str, table: &str) -> Result<Vec<SeqInfo>, String> {
    let fq = format!("{}.{}", qi(schema), qi(table));
    let rows = src
        .query(
            "SELECT a.attname::text, s.seqincrement, s.seqmin, s.seqmax, s.seqstart, s.seqcycle, s.seqcache, pg_sequence_last_value(s.seqrelid) \
             FROM pg_attribute a JOIN pg_depend d ON d.refobjid = a.attrelid AND d.refobjsubid = a.attnum \
               AND d.refclassid = 'pg_class'::regclass AND d.classid = 'pg_class'::regclass AND d.deptype IN ('a', 'i') \
             JOIN pg_sequence s ON s.seqrelid = d.objid \
             WHERE a.attrelid = $1::text::regclass AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            &[&fq],
        )
        .map_err(pg::pg_err)?;
    Ok(rows
        .into_iter()
        .map(|r| SeqInfo {
            col: r.get(0),
            incr: r.get(1),
            min: r.get(2),
            max: r.get(3),
            start: r.get(4),
            cycle: r.get(5),
            cache: r.get(6),
            last: r.get(7),
        })
        .collect())
}

/// Opsi sequence sumber (increment, batas, start, cycle, cache) dipasang di tujuan, sebelum data masuk.
/// `RESTART` perlu: `SET START` saja tidak menggeser nilai awal sequence yang sudah dibuat.
pub(crate) fn seq_options_sql(tfq: &str, q: &SeqInfo) -> String {
    format!(
        "ALTER TABLE {tfq} ALTER COLUMN {} SET INCREMENT BY {} SET MINVALUE {} SET MAXVALUE {} SET START WITH {} SET {} SET CACHE {} RESTART",
        qi(&q.col),
        q.incr,
        q.min,
        q.max,
        q.start,
        if q.cycle { "CYCLE" } else { "NO CYCLE" },
        q.cache
    )
}

/// Posisi sequence tujuan tidak boleh lebih rendah dari sumber (id yang pernah dibagikan tidak dipakai ulang).
/// Mengembalikan nilai berikutnya bila dimajukan.
pub(crate) fn advance_seq_to_source(tgt: &mut Client, tgt_schema: &str, table: &str, q: &SeqInfo) -> Result<Option<i64>, String> {
    let Some(last) = q.last else { return Ok(None) };
    if q.incr <= 0 {
        return Ok(None);
    }
    let Some(want) = last.checked_add(q.incr).filter(|w| *w <= q.max) else { return Ok(None) };
    let fq = format!("{}.{}", qi(tgt_schema), qi(table));
    let seq: Option<String> =
        tgt.query_one("SELECT pg_get_serial_sequence($1::text, $2::text)", &[&fq, &q.col]).map_err(pg::pg_err)?.get(0);
    let Some(seq) = seq else { return Ok(None) };
    let row = tgt.query_one(&format!("SELECT last_value, is_called FROM {seq}"), &[]).map_err(pg::pg_err)?;
    let (cur_last, called): (i64, bool) = (row.get(0), row.get(1));
    let cur_next = if called { cur_last.saturating_add(q.incr) } else { cur_last };
    if want <= cur_next {
        return Ok(None);
    }
    tgt.execute("SELECT setval($1::text::regclass, $2, false)", &[&seq, &want]).map_err(pg::pg_err)?;
    Ok(Some(want))
}

pub(crate) struct Extra {
    /// ADD CONSTRAINT unique / check / exclusion: (nama, definisi)
    pub constraints: Vec<(String, String)>,
    /// CREATE INDEX untuk index non-primary yang tidak dibackup constraint.
    pub indexes: Vec<(String, String)>,
}

/// Kunci partisi (`RANGE (kolom)`, `LIST (…)`, `HASH (…)`) bila tabel adalah tabel induk berpartisi.
pub(crate) fn partition_key(src: &mut Client, schema: &str, table: &str) -> Result<Option<String>, String> {
    let fq = format!("{}.{}", qi(schema), qi(table));
    let row = src.query_one("SELECT pg_get_partkeydef($1::text::regclass)", &[&fq]).map_err(pg::pg_err)?;
    Ok(row.get(0))
}

/// Pernyataan `CREATE TABLE … PARTITION OF …` untuk seluruh pohon partisi di bawah `table` (induk dulu, lalu anaknya),
/// beserta nama partisinya. `tq` menghasilkan nama tabel yang dikualifikasi untuk tujuan.
pub(crate) fn partition_tree(
    src: &mut Client,
    schema: &str,
    table: &str,
    tq: &dyn Fn(&str) -> String,
) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    let fq = format!("{}.{}", qi(schema), qi(table));
    let rows = src
        .query(
            "SELECT c.relname::text, pg_get_expr(c.relpartbound, c.oid), pg_get_partkeydef(c.oid) FROM pg_inherits i \
             JOIN pg_class c ON c.oid = i.inhrelid WHERE i.inhparent = $1::text::regclass AND c.relispartition ORDER BY c.oid",
            &[&fq],
        )
        .map_err(pg::pg_err)?;
    for r in rows {
        let (name, bound, key): (String, String, Option<String>) = (r.get(0), r.get(1), r.get(2));
        let mut sql = format!("CREATE TABLE {} PARTITION OF {} {bound}", tq(&name), tq(table));
        if let Some(k) = key {
            sql.push_str(&format!(" PARTITION BY {k}"));
        }
        out.push((name.clone(), sql));
        out.extend(partition_tree(src, schema, &name, tq)?);
    }
    Ok(out)
}

/// Rancangan tabel sumber untuk disalin: hanya PRIMARY KEY lewat designer (unique/check/index/FK menyusul setelah data),
/// kolom serial menjadi IDENTITY, `GENERATED ALWAYS` menjadi `BY DEFAULT`, default angka ditulis sebagai ekspresi.
/// Mengembalikan rancangan dan catatan untuk laporan.
pub(crate) fn copy_design(src: &mut Client, schema: &str, table: &str) -> Result<(designer::TableDesign, String), String> {
    let mut design = designer_pg::load_table(src, schema, table)?;
    let serials = serial_cols(src, schema, table)?;
    let always = identity_always_cols(src, schema, table)?;
    let mut notes = String::new();
    design.original = None;
    design.fks.clear();
    design.indexes.retain(|x| x.kind == "PRIMARY");
    for x in design.indexes.iter_mut() {
        x.original = None;
    }
    for c in design.columns.iter_mut() {
        c.original = None;
        // Default angka pada kolom numerik ditulis apa adanya (0), bukan string literal ('0') seperti di Designer.
        if c.default_kind == "value" && is_numeric_type(&c.data_type) && c.default_value.parse::<f64>().is_ok() {
            c.default_kind = "expr".into();
        }
        if serials.contains(&c.name) {
            c.auto_increment = true;
            c.default_kind = "none".into();
            c.default_value.clear();
            notes.push_str(&tr!(
                "Kolom {} (serial) menjadi IDENTITY di tujuan. ",
                "Column {} (serial) becomes IDENTITY on the target. ",
                c.name
            ));
        }
    }
    if !always.is_empty() {
        notes.push_str(&tr!(
            "Kolom {} (GENERATED ALWAYS) menjadi BY DEFAULT di tujuan agar data bisa disalin. ",
            "Column {} (GENERATED ALWAYS) becomes BY DEFAULT on the target so data can be copied. ",
            always.join(", ")
        ));
    }
    Ok((design, notes))
}

fn serial_cols(src: &mut Client, schema: &str, table: &str) -> Result<Vec<String>, String> {
    let fq = format!("{}.{}", qi(schema), qi(table));
    let rows = src
        .query(
            "SELECT a.attname::text FROM pg_attribute a \
             WHERE a.attrelid = $1::text::regclass AND a.attnum > 0 AND NOT a.attisdropped AND a.attidentity = '' \
             AND pg_get_serial_sequence($1::text, a.attname::text) IS NOT NULL",
            &[&fq],
        )
        .map_err(pg::pg_err)?;
    Ok(rows.into_iter().map(|r| r.get(0)).collect())
}

fn identity_always_cols(src: &mut Client, schema: &str, table: &str) -> Result<Vec<String>, String> {
    let fq = format!("{}.{}", qi(schema), qi(table));
    let rows = src
        .query(
            "SELECT a.attname::text FROM pg_attribute a WHERE a.attrelid = $1::text::regclass AND a.attnum > 0 \
             AND NOT a.attisdropped AND a.attidentity = 'a'",
            &[&fq],
        )
        .map_err(pg::pg_err)?;
    Ok(rows.into_iter().map(|r| r.get(0)).collect())
}

pub(crate) fn extras(src: &mut Client, schema: &str, table: &str, tgt_schema: &str) -> Result<Extra, String> {
    let fq = format!("{}.{}", qi(schema), qi(table));
    let constraints = src
        .query(
            "SELECT conname::text, pg_get_constraintdef(oid, true) FROM pg_constraint \
             WHERE conrelid = $1::text::regclass AND conparentid = 0 AND contype IN ('u', 'x', 'c') ORDER BY CASE contype WHEN 'u' THEN 0 WHEN 'x' THEN 1 ELSE 2 END, conname",
            &[&fq],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    let tgt_fq = format!("{}.{}", qi(tgt_schema), qi(table));
    let mut indexes = Vec::new();
    let rows = src
        .query(
            "SELECT i.indexrelid::regclass::text, pg_get_indexdef(i.indexrelid) FROM pg_index i \
             WHERE i.indrelid = $1::text::regclass AND NOT i.indisprimary \
             AND NOT EXISTS (SELECT 1 FROM pg_inherits h WHERE h.inhrelid = i.indexrelid) \
             AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid AND k.contype IN ('p', 'u', 'x')) \
             ORDER BY i.indexrelid",
            &[&fq],
        )
        .map_err(pg::pg_err)?;
    for r in rows {
        let name: String = r.get(0);
        let def: String = r.get(1);
        let def = retarget_indexdef(&def, &tgt_fq)
            .ok_or_else(|| tr!("Definisi index '{name}' tidak dikenali: {def}", "Index definition '{name}' not recognized: {def}"))?;
        indexes.push((name, def));
    }
    Ok(Extra { constraints, indexes })
}

pub(crate) fn foreign_keys(src: &mut Client, schema: &str) -> Result<Vec<(String, String, String)>, String> {
    // search_path sesi sumber sudah diarahkan ke schema sumber → referensi sesama schema tidak dikualifikasi.
    let rows = src
        .query(
            "SELECT t.relname::text, k.conname::text, pg_get_constraintdef(k.oid, true) FROM pg_constraint k \
             JOIN pg_class t ON t.oid = k.conrelid JOIN pg_namespace n ON n.oid = t.relnamespace \
             WHERE k.contype = 'f' AND k.conparentid = 0 AND n.nspname = $1 ORDER BY t.relname, k.conname",
            &[&schema],
        )
        .map_err(pg::pg_err)?;
    Ok(rows.into_iter().map(|r| (r.get(0), r.get(1), r.get(2))).collect())
}

fn names(c: &mut Client, schema: &str, kinds: &str) -> Result<Vec<String>, String> {
    let rows = c
        .query(
            &format!(
                "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relkind IN ({kinds}) ORDER BY c.oid"
            ),
            &[&schema],
        )
        .map_err(pg::pg_err)?;
    Ok(rows.into_iter().map(|r| r.get(0)).collect())
}

/// Objek yang tidak ikut disalin, dilaporkan sebagai peringatan agar tidak ada kejutan setelah migrasi.
pub(crate) fn unsupported(src: &mut Client, schema: &str) -> Vec<Issue> {
    let mut out = Vec::new();
    let mut add = |what: &str, names: Vec<String>, hint: &str| {
        if !names.is_empty() {
            let shown: Vec<String> = names.iter().take(8).cloned().collect();
            let more = if names.len() > 8 { tr!(" (+{} lainnya)", " (+{} more)", names.len() - 8) } else { String::new() };
            out.push(Issue::new(
                "warn",
                "tidak_disalin",
                what,
                tr!("{} tidak disalin: {}{more}. {hint}", "{} not copied: {}{more}. {hint}", names.len(), shown.join(", ")),
            ));
        }
    };
    let q = |c: &mut Client, sql: &str| -> Vec<String> {
        c.query(sql, &[&schema]).map(|rows| rows.into_iter().map(|r| r.get::<_, String>(0)).collect()).unwrap_or_default()
    };
    add(
        &tr!("tipe dasar (bahasa C)", "base types (C language)"),
        q(
            src,
            "SELECT t.typname::text FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
             JOIN pg_proc f ON f.oid = t.typinput JOIN pg_language l ON l.oid = f.prolang \
             WHERE n.nspname = $1 AND t.typtype = 'b' AND t.typcategory <> 'A' AND l.lanname = 'c' \
             AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = t.oid AND d.deptype = 'e') ORDER BY 1",
        ),
        &tr!("Tipe ini disalin, tetapi fungsi I/O-nya bahasa C: library-nya harus terpasang di server tujuan, bila tidak pembuatannya gagal.", "This type is copied, but its I/O functions are in C: the library must be installed on the target server, otherwise creating it fails."),
    );
    out
}

pub(crate) fn run_inner(
    spec: &CloneSpec,
    sc: &ConnConfig,
    tc: &ConnConfig,
    job: &str,
    progress: &dyn Fn(Progress),
    rep: &mut CloneReport,
) -> Result<(), String> {
    if spec.existing == "drop" && !spec.confirm_drop {
        return Err(tr!(
            "Opsi DROP tabel yang sudah ada butuh konfirmasi eksplisit.",
            "The option to DROP existing tables needs explicit confirmation."
        ));
    }
    let mut src = pg::connect(sc)?;
    let mut tgt = pg::connect(tc)?;
    let ns = src.query_opt("SELECT 1 FROM pg_namespace WHERE nspname = $1", &[&spec.src_db]).map_err(pg::pg_err)?;
    if ns.is_none() {
        return Err(tr!("Schema sumber '{}' tidak ditemukan.", "Source schema '{}' not found.", spec.src_db));
    }
    // Dua profil berbeda bisa menuju database yang sama: tanpa cek ini opsi DROP menghapus tabel sumber.
    if spec.src_db == spec.tgt_db && pg::same_database(&mut src, &mut tgt)? {
        return Err(tr!(
            "Sumber dan tujuan adalah schema yang sama ({}) di database yang sama — pakai nama schema atau database lain.",
            "Source and target are the same schema ({}) in the same database — use another schema name or database.",
            spec.src_db
        ));
    }
    let create_schema = designer_pg::create_schema_sql(&spec.tgt_db)?.replacen("CREATE SCHEMA", "CREATE SCHEMA IF NOT EXISTS", 1);
    tgt.batch_execute(&create_schema).map_err(pg::pg_err)?;
    // Definisi constraint/view dibaca dengan search_path = schema sumber (rujukan sesama schema tidak dikualifikasi),
    // lalu dijalankan di tujuan dengan search_path = schema tujuan.
    src.batch_execute(&format!("SET search_path = {}, public", qi(&spec.src_db))).map_err(pg::pg_err)?;
    tgt.batch_execute(&format!("SET search_path = {}, public", qi(&spec.tgt_db))).map_err(pg::pg_err)?;

    // Isi fungsi SQL boleh merujuk tabel yang belum ada saat fungsi dibuat (tabel menyusul).
    tgt.batch_execute("SET check_function_bodies = off").map_err(pg::pg_err)?;
    rep.issues.extend(unsupported(&mut src, &spec.src_db));
    if !spec.copy_objects {
        rep.issues.push(Issue::new(
            "warn",
            "tidak_disalin",
            "fungsi/trigger",
            tr!("Fungsi, prosedur, dan trigger tidak disalin karena opsi salin objek dimatikan; DEFAULT/CHECK yang memakai fungsi akan gagal.", "Functions, procedures, and triggers are not copied because the copy-objects option is off; DEFAULT/CHECK clauses that use functions will fail."),
        ));
    }
    // Tipe (enum/domain/composite/range) selalu disalin: kolom yang memakainya tidak bisa dibuat tanpa tipenya.
    clone_pg_objs::copy_types(&mut src, &mut tgt, spec, &mut rep.objects)?;
    // Sequence mandiri (DEFAULT nextval(...)) juga dibutuhkan tabel.
    clone_pg_objs::copy_sequences(&mut src, &mut tgt, spec, &mut rep.objects)?;
    // Fungsi dibuat sebelum tabel agar DEFAULT/CHECK/index yang memakainya bisa dipasang; yang gagal diulang setelah tabel ada.
    let mut late_funcs = Vec::new();
    if spec.copy_objects {
        let (items, refs) = clone_pg_objs::collect_functions(&mut src, &mut tgt, spec, &mut rep.objects)?;
        if !refs.is_empty() {
            rep.issues.push(Issue::new(
                "warn",
                "tidak_disalin",
                "fungsi",
                tr!(
                    "Isi fungsi merujuk schema sumber \"{}\" dan tidak diubah: {}.",
                    "Function body refers to the source schema \"{}\" and is not changed: {}.",
                    spec.src_db,
                    refs.join(", ")
                ),
            ));
        }
        late_funcs = clone_pg_objs::create_all(&mut tgt, items, &mut rep.objects, false);
    }

    let list: Vec<String> = src
        .query(
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p') AND NOT c.relispartition ORDER BY c.relname",
            &[&spec.src_db],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| r.get::<_, String>(0))
        .filter(|n| spec.tables.is_empty() || spec.tables.contains(n))
        .collect();
    let existing = names(&mut tgt, &spec.tgt_db, "'r', 'p', 'v', 'm'")?;
    let total = list.len() as u64;
    let mut copied: Vec<String> = Vec::new();

    for (i, table) in list.iter().enumerate() {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
        }
        let t0 = Instant::now();
        let label = format!("[{}/{}] {}", i + 1, total, table);
        progress(Progress { job: job.into(), stage: "tabel".into(), done: i as u64, total, message: label.clone() });
        let mut res = TableResult { table: table.clone(), status: "ok".into(), ..Default::default() };
        let finish = |res: TableResult, rep: &mut CloneReport| {
            emit_table_done(progress, job, (i + 1) as u64, total, &label, &res, t0.elapsed().as_millis());
            rep.tables.push(res);
        };

        if existing.contains(table) {
            if spec.existing == "drop" {
                if let Err(e) = tgt.batch_execute(&format!("DROP TABLE {}.{}", qi(&spec.tgt_db), qi(table))) {
                    res.status = "gagal".into();
                    res.message = tr!("Gagal DROP tabel lama: {}", "Failed to DROP the old table: {}", pg::pg_err(e));
                    finish(res, rep);
                    continue;
                }
            } else {
                res.status = "dilewati".into();
                res.message = tr!("Tabel sudah ada di tujuan.", "The table already exists on the target.");
                finish(res, rep);
                continue;
            }
        }

        let (design, notes) = copy_design(&mut src, &spec.src_db, table)?;
        res.message.push_str(&notes);
        let ex = extras(&mut src, &spec.src_db, table, &spec.tgt_db)?;
        let seqs = seq_infos(&mut src, &spec.src_db, table)?;
        let mut plan = match designer_pg::plan_create_opts(&spec.tgt_db, &design, true) {
            Ok(p) => p,
            Err(e) => {
                res.status = "gagal".into();
                res.message.push_str(&e);
                finish(res, rep);
                continue;
            }
        };
        // Tabel berpartisi: induk dibuat dengan PARTITION BY, lalu seluruh pohon partisinya (data masuk lewat induk).
        let mut parts: Vec<String> = Vec::new();
        if let Some(key) = partition_key(&mut src, &spec.src_db, table)? {
            plan.statements[0].push_str(&format!(" PARTITION BY {key}"));
            let tgt_db = spec.tgt_db.clone();
            let tree = partition_tree(&mut src, &spec.src_db, table, &|n| format!("{}.{}", qi(&tgt_db), qi(n)))?;
            for (name, sql) in tree {
                parts.push(name);
                plan.statements.push(sql);
            }
            res.message.push_str(&tr!("Tabel berpartisi ({key}): {} partisi. ", "Partitioned table ({key}): {} partitions. ", parts.len()));
        }
        res.ddl = plan.statements.join(";\n");
        // Koneksi transaksi baru tidak mewarisi search_path sesi ini; tipe enum/domain schema tujuan harus bisa ditemukan.
        let mut stmts = vec![format!("SET LOCAL search_path = {}, public", qi(&spec.tgt_db))];
        stmts.extend(plan.statements.iter().cloned());
        let applied = designer_pg::exec_transaction(tc, &stmts)?;
        if let Some(e) = applied.error {
            res.status = "gagal".into();
            res.message.push_str(&format!("CREATE TABLE gagal: {e}"));
            finish(res, rep);
            continue;
        }

        // Opsi sequence sumber (mis. identity START 1000 INCREMENT 5) dibawa ke tujuan sebelum data masuk.
        if !seqs.is_empty() {
            let tfq0 = format!("{}.{}", qi(&spec.tgt_db), qi(table));
            for q in &seqs {
                if let Err(e) = tgt.batch_execute(&seq_options_sql(&tfq0, q)) {
                    res.message.push_str(&tr!(
                        "Opsi sequence kolom {} tidak bisa disalin: {}. ",
                        "Sequence options for column {} could not be copied: {}. ",
                        q.col,
                        pg::pg_err(e)
                    ));
                }
            }
        }

        let mappings: Vec<Mapping> = design
            .columns
            .iter()
            .filter(|c| c.generated.is_empty())
            .map(|c| Mapping {
                target: c.name.clone(),
                mode: "column".into(),
                sources: vec![c.name.clone()],
                separator: String::new(),
                constant: String::new(),
                transforms: vec![],
                ..Default::default()
            })
            .collect();
        let tspec = TransferSpec {
            src_conn: spec.src_conn.clone(),
            src_db: spec.src_db.clone(),
            src_table: table.clone(),
            joins: vec![],
            tgt_conn: spec.tgt_conn.clone(),
            tgt_db: spec.tgt_db.clone(),
            tgt_table: table.clone(),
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
        let r = transfer::execute(&tspec, job, &sub);
        res.rows = r.rows_written;
        res.verdict = r.verdict.clone();
        if let Some(e) = &r.error {
            res.status = "gagal".into();
            res.message.push_str(e);
            let errs: Vec<String> =
                r.issues.iter().filter(|x| x.level == "error").map(|x| format!("{}: {}", x.object, x.message)).collect();
            if !errs.is_empty() {
                res.message.push_str(&format!("\n{}", errs.join("\n")));
            }
            finish(res, rep);
            continue;
        }
        res.message.push_str(&r.verdict_detail);
        copied.push(table.clone());
        for q in &seqs {
            match advance_seq_to_source(&mut tgt, &spec.tgt_db, table, q) {
                Ok(Some(n)) => res.message.push_str(&tr!(
                    " Posisi sequence {} dipertahankan seperti sumber (berikutnya {n}).",
                    " Sequence position {} kept as on the source (next {n}).",
                    q.col
                )),
                Ok(None) => {}
                Err(e) => rep.issues.push(Issue::new(
                    "warn",
                    "sequence",
                    &format!("{}.{}", table, q.col),
                    tr!(
                        "Posisi sequence tidak bisa disamakan dengan sumber: {e}",
                        "The sequence position could not be matched to the source: {e}"
                    ),
                )),
            }
        }

        // Constraint unique/check/exclusion + index sekunder, dipasang setelah data masuk.
        let tfq = format!("{}.{}", qi(&spec.tgt_db), qi(table));
        let mut ok_n = 0;
        let mut errs: Vec<String> = Vec::new();
        for (name, def) in &ex.constraints {
            match tgt.batch_execute(&format!("ALTER TABLE {tfq} ADD CONSTRAINT {} {def}", qi(name))) {
                Ok(_) => ok_n += 1,
                Err(e) => errs.push(format!("constraint {name}: {}", pg::pg_err(e))),
            }
        }
        // Constraint/index yang hanya dimiliki satu partisi (bukan turunan induk).
        for child in &parts {
            let cex = extras(&mut src, &spec.src_db, child, &spec.tgt_db)?;
            let cfq = format!("{}.{}", qi(&spec.tgt_db), qi(child));
            for (name, def) in &cex.constraints {
                match tgt.batch_execute(&format!("ALTER TABLE {cfq} ADD CONSTRAINT {} {def}", qi(name))) {
                    Ok(_) => ok_n += 1,
                    Err(e) => errs.push(format!("{child}: constraint {name}: {}", pg::pg_err(e))),
                }
            }
            for (name, def) in &cex.indexes {
                match tgt.batch_execute(def) {
                    Ok(_) => ok_n += 1,
                    Err(e) => errs.push(format!("{child}: index {name}: {}", pg::pg_err(e))),
                }
            }
        }
        for (name, def) in &ex.indexes {
            match tgt.batch_execute(def) {
                Ok(_) => ok_n += 1,
                Err(e) => errs.push(format!("index {name}: {}", pg::pg_err(e))),
            }
        }
        if ok_n > 0 {
            res.message.push_str(&tr!(" {ok_n} constraint/index tambahan terpasang.", " {ok_n} additional constraints/indexes added."));
        }
        if !errs.is_empty() {
            res.status = "gagal".into();
            res.message.push_str(&format!("\nGagal memasang: {}", errs.join("; ")));
        }
        finish(res, rep);
    }

    // Foreign key: setelah semua data masuk, server memvalidasi seluruh baris. Hanya untuk tabel yang berhasil disalin.
    let fks: Vec<_> = foreign_keys(&mut src, &spec.src_db)?.into_iter().filter(|(t, _, _)| copied.contains(t)).collect();
    let n = fks.len() as u64;
    for (k, (table, name, def)) in fks.iter().enumerate() {
        progress(Progress {
            job: job.into(),
            stage: "fk".into(),
            done: k as u64,
            total: n,
            message: format!("Foreign key {table}.{name}"),
        });
        let sql = format!("ALTER TABLE {}.{} ADD CONSTRAINT {} {def}", qi(&spec.tgt_db), qi(table), qi(name));
        let (status, message) = match tgt.batch_execute(&sql) {
            Ok(_) => {
                ("ok", tr!("Terpasang & seluruh data lolos validasi referensial.", "Added, and all data passed referential validation."))
            }
            Err(e) => (
                "gagal",
                tr!(
                    "{}. Periksa baris anak yatim atau tabel induk yang tidak ikut disalin.",
                    "{}. Check for orphaned child rows or parent tables that were not copied.",
                    pg::pg_err(e)
                ),
            ),
        };
        rep.foreign_keys.push(TableResult {
            table: format!("{table}.{name}"),
            status: status.into(),
            message,
            ddl: sql,
            ..Default::default()
        });
    }

    let mut allowed = copied.clone();
    if spec.copy_objects {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
        }
        let views = copy_views(&mut src, &mut tgt, spec, job, progress)?;
        allowed.extend(views.iter().filter(|v| v.status == "ok").map(|v| v.table.clone()));
        rep.objects.extend(views);
        clone_pg_objs::create_all(&mut tgt, late_funcs, &mut rep.objects, true);
        clone_pg_objs::copy_triggers(&mut src, &mut tgt, spec, &allowed, &mut rep.objects)?;
    }
    // Komentar objek (view, fungsi, tipe, sequence, index, constraint, trigger, …); tabel dan kolom dibawa Designer.
    clone_pg_objs::copy_comments(&mut src, &mut tgt, spec, &allowed, &mut rep.objects)?;
    if spec.copy_objects {
        // Owner dipindahkan sebelum GRANT (mengganti owner menulis ulang ACL).
        if spec.copy_owner {
            clone_pg_objs::copy_owners(&mut src, &mut tgt, spec, &mut rep.objects)?;
        }
        // Hak akses (GRANT) paling akhir: semua objeknya sudah ada. Role yang tidak ada di tujuan dilewati.
        clone_pg_objs::copy_grants(&mut src, &mut tgt, spec, &mut rep.objects)?;
    }
    if spec.copy_large_objects {
        clone_pg_objs::copy_large_objects(&mut src, &mut tgt, spec.copy_owner, spec.copy_objects, &mut rep.objects)?;
    }
    progress(Progress { job: job.into(), stage: "selesai".into(), done: total, total, message: "Selesai".into() });
    Ok(())
}

/// View & materialized view. Urutan pembuatan (oid) bisa tidak sama dengan urutan dependensi, jadi yang gagal
/// diulang selama masih ada kemajuan.
fn copy_views(
    src: &mut Client,
    tgt: &mut Client,
    spec: &CloneSpec,
    job: &str,
    progress: &dyn Fn(Progress),
) -> Result<Vec<TableResult>, String> {
    let rows = src
        .query(
            "SELECT c.relname::text, c.relkind::text, pg_get_viewdef(c.oid, true) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('v', 'm') ORDER BY c.oid",
            &[&spec.src_db],
        )
        .map_err(pg::pg_err)?;
    let existing = names(tgt, &spec.tgt_db, "'r', 'p', 'v', 'm'")?;
    let mut out: Vec<TableResult> = Vec::new();
    let mut pending: Vec<(String, String, String)> = Vec::new();
    for r in rows {
        let (name, kind, def): (String, String, Option<String>) = (r.get(0), r.get(1), r.get(2));
        let kind_label = if kind == "m" { "MATERIALIZED VIEW" } else { "VIEW" };
        let mut res = TableResult { table: name.clone(), status: "ok".into(), verdict: kind_label.into(), ..Default::default() };
        if existing.contains(&name) {
            if spec.existing == "drop" {
                let kw = if kind == "m" { "MATERIALIZED VIEW" } else { "VIEW" };
                if let Err(e) = tgt.batch_execute(&format!("DROP {kw} {}.{}", qi(&spec.tgt_db), qi(&name))) {
                    res.status = "gagal".into();
                    res.message = tr!("Gagal DROP view lama: {}", "Failed to DROP the old view: {}", pg::pg_err(e));
                    out.push(res);
                    continue;
                }
            } else {
                res.status = "dilewati".into();
                res.message = tr!("Sudah ada di tujuan.", "Already exists on the target.");
                out.push(res);
                continue;
            }
        }
        pending.push((name, kind, def.unwrap_or_default().trim_end().trim_end_matches(';').to_string()));
        out.push(res);
    }
    let mut last_err: std::collections::HashMap<String, String> = Default::default();
    loop {
        let mut progressed = false;
        let mut still: Vec<(String, String, String)> = Vec::new();
        for (name, kind, def) in pending {
            let kw = if kind == "m" { "MATERIALIZED VIEW" } else { "VIEW" };
            let tail = if kind == "m" { " WITH DATA" } else { "" };
            let sql = format!("CREATE {kw} {}.{} AS\n{def}{tail}", qi(&spec.tgt_db), qi(&name));
            progress(Progress {
                job: job.into(),
                stage: "objek".into(),
                done: 0,
                total: 0,
                message: tr!("Objek: {kw} {name}", "Object: {kw} {name}"),
            });
            match tgt.batch_execute(&sql) {
                Ok(_) => {
                    progressed = true;
                    if let Some(r) = out.iter_mut().find(|r| r.table == name) {
                        r.ddl = sql;
                        r.message = "Dibuat.".into();
                    }
                }
                Err(e) => {
                    last_err.insert(name.clone(), pg::pg_err(e));
                    still.push((name, kind, def));
                }
            }
        }
        pending = still;
        if pending.is_empty() || !progressed {
            break;
        }
    }
    for (name, kind, def) in pending {
        if let Some(r) = out.iter_mut().find(|r| r.table == name) {
            let kw = if kind == "m" { "MATERIALIZED VIEW" } else { "VIEW" };
            let tail = if kind == "m" { " WITH DATA" } else { "" };
            r.status = "gagal".into();
            // Statement lengkap: bisa dijalankan ulang (Gabung mencobanya lagi setelah semua schema tersalin).
            r.ddl = format!("CREATE {kw} {}.{} AS\n{def}{tail}", qi(&spec.tgt_db), qi(&name));
            r.message = last_err.get(&name).cloned().unwrap_or_default();
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn seq_options_sql_renders_all_options() {
        let q = super::SeqInfo { col: "Id".into(), incr: -2, min: -100, max: -1, start: -1, cycle: true, cache: 5, last: None };
        assert_eq!(
            super::seq_options_sql("\"s\".\"t\"", &q),
            "ALTER TABLE \"s\".\"t\" ALTER COLUMN \"Id\" SET INCREMENT BY -2 SET MINVALUE -100 SET MAXVALUE -1 SET START WITH -1 SET CYCLE SET CACHE 5 RESTART"
        );
        let q = super::SeqInfo { cycle: false, ..q };
        assert!(super::seq_options_sql("t", &q).contains("SET NO CYCLE"));
    }

    use super::*;

    #[test]
    fn numeric_type_detection() {
        for t in ["INTEGER", "BIGINT", "SMALLINT", "NUMERIC", "DOUBLE PRECISION", "REAL"] {
            assert!(is_numeric_type(t), "{t}");
        }
        for t in ["TEXT", "CHARACTER VARYING", "BOOLEAN", "UUID", "TIMESTAMP WITH TIME ZONE"] {
            assert!(!is_numeric_type(t), "{t}");
        }
    }

    #[test]
    fn retarget_replaces_table_only() {
        let d = "CREATE UNIQUE INDEX uq_email ON sales.customers USING btree (email) WHERE (email IS NOT NULL)";
        assert_eq!(
            retarget_indexdef(d, "\"baru\".\"customers\"").unwrap(),
            "CREATE UNIQUE INDEX uq_email ON \"baru\".\"customers\" USING btree (email) WHERE (email IS NOT NULL)"
        );
        let d2 = "CREATE INDEX idx_gin ON public.\"Tabel X\" USING gin (profil jsonb_path_ops)";
        assert!(retarget_indexdef(d2, "\"s\".\"Tabel X\"").unwrap().contains("ON \"s\".\"Tabel X\" USING gin (profil jsonb_path_ops)"));
        assert!(retarget_indexdef("bukan index", "x").is_none());
    }
}
