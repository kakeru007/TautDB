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
    pub name: String,
    pub kind: &'static str,
    pub sql: String,
    pub note: String,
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
        message: "Sudah ada di tujuan.".into(),
        ..Default::default()
    });
}

fn failed(out: &mut Vec<TableResult>, name: String, kind: &str, msg: String) {
    out.push(TableResult { table: name, status: "gagal".into(), verdict: kind.into(), message: msg, ..Default::default() });
}

/// Enum dan domain. Selalu disalin (tabel yang memakainya tidak bisa dibuat tanpa tipenya).
pub(crate) fn copy_types(src: &mut Client, tgt: &mut Client, spec: &CloneSpec, out: &mut Vec<TableResult>) -> Result<(), String> {
    let have: Vec<String> = tgt
        .query(
            "SELECT t.typname::text FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE n.nspname = $1 AND t.typtype IN ('e', 'd')",
            &[&spec.tgt_db],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| r.get(0))
        .collect();
    let mut items: Vec<Item> = Vec::new();
    let ext = "NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = t.oid AND d.deptype = 'e')";
    for r in src
        .query(
            &format!(
                "SELECT t.typname::text, array_agg(e.enumlabel::text ORDER BY e.enumsortorder) FROM pg_type t \
                 JOIN pg_namespace n ON n.oid = t.typnamespace JOIN pg_enum e ON e.enumtypid = t.oid \
                 WHERE n.nspname = $1 AND t.typtype = 'e' AND {ext} GROUP BY t.oid, t.typname ORDER BY t.oid"
            ),
            &[&spec.src_db],
        )
        .map_err(pg::pg_err)?
    {
        let (name, labels): (String, Vec<String>) = (r.get(0), r.get(1));
        if have.contains(&name) {
            if spec.existing == "drop" {
                if let Err(e) = tgt.batch_execute(&format!("DROP TYPE {}.{}", qi(&spec.tgt_db), qi(&name))) {
                    failed(out, name, "ENUM", format!("Gagal DROP tipe lama: {}", pg::pg_err(e)));
                    continue;
                }
            } else {
                skipped(out, name, "ENUM");
                continue;
            }
        }
        let list: Vec<String> = labels.iter().map(|l| ql(l)).collect();
        items.push(Item {
            sql: format!("CREATE TYPE {}.{} AS ENUM ({})", qi(&spec.tgt_db), qi(&name), list.join(", ")),
            name,
            kind: "ENUM",
            note: String::new(),
        });
    }
    for r in src
        .query(
            &format!(
                "SELECT t.oid, t.typname::text, format_type(t.typbasetype, t.typtypmod), t.typnotnull, pg_get_expr(t.typdefaultbin, 0), \
                   CASE WHEN t.typcollation <> 0 AND t.typcollation IS DISTINCT FROM (SELECT b.typcollation FROM pg_type b WHERE b.oid = t.typbasetype) \
                        THEN (SELECT quote_ident(cn.nspname) || '.' || quote_ident(c.collname) FROM pg_collation c JOIN pg_namespace cn ON cn.oid = c.collnamespace WHERE c.oid = t.typcollation) END \
                 FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
                 WHERE n.nspname = $1 AND t.typtype = 'd' AND {ext} ORDER BY t.oid"
            ),
            &[&spec.src_db],
        )
        .map_err(pg::pg_err)?
    {
        let oid: u32 = r.get(0);
        let (name, base, notnull, dflt, coll): (String, String, bool, Option<String>, Option<String>) =
            (r.get(1), r.get(2), r.get(3), r.get(4), r.get(5));
        if have.contains(&name) {
            if spec.existing == "drop" {
                if let Err(e) = tgt.batch_execute(&format!("DROP DOMAIN {}.{}", qi(&spec.tgt_db), qi(&name))) {
                    failed(out, name, "DOMAIN", format!("Gagal DROP domain lama: {}", pg::pg_err(e)));
                    continue;
                }
            } else {
                skipped(out, name, "DOMAIN");
                continue;
            }
        }
        let mut sql = format!("CREATE DOMAIN {}.{} AS {base}", qi(&spec.tgt_db), qi(&name));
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
        items.push(Item { name, kind: "DOMAIN", sql, note: String::new() });
    }
    create_all(tgt, items, out, true);
    Ok(())
}

/// Fungsi & prosedur (bukan agregat, bukan milik ekstensi). Mengembalikan yang belum berhasil untuk dicoba lagi
/// setelah tabel ada (`final_pass = false`), dan nama fungsi yang isinya merujuk schema sumber.
pub(crate) fn collect_functions(
    src: &mut Client,
    tgt: &mut Client,
    spec: &CloneSpec,
    out: &mut Vec<TableResult>,
) -> Result<(Vec<Item>, Vec<String>), String> {
    let have: Vec<String> = tgt
        .query(
            "SELECT p.proname::text || '(' || pg_get_function_identity_arguments(p.oid) || ')' FROM pg_proc p \
             JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1 AND p.prokind IN ('f', 'p')",
            &[&spec.tgt_db],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| norm_sig(&r.get::<_, String>(0)))
        .collect();
    let rows = src
        .query(
            "SELECT p.proname::text, p.prokind::text, pg_get_function_identity_arguments(p.oid), \
                    quote_ident(n.nspname) || '.' || quote_ident(p.proname), pg_get_functiondef(p.oid) \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e') ORDER BY p.oid",
            &[&spec.src_db],
        )
        .map_err(pg::pg_err)?;
    let mut items = Vec::new();
    let mut refs_src = Vec::new();
    let marker = format!("{}.", spec.src_db.to_lowercase());
    let marker_q = format!("{}.", qi(&spec.src_db).to_lowercase());
    for r in rows {
        let (name, kind, idargs, qname, def): (String, String, String, String, String) = (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4));
        let label = if kind == "p" { "PROCEDURE" } else { "FUNCTION" };
        let sig = norm_sig(&format!("{name}({idargs})"));
        if have.contains(&sig) {
            if spec.existing == "drop" {
                if let Err(e) = tgt.batch_execute(&format!("DROP {label} {}.{}({idargs})", qi(&spec.tgt_db), qi(&name))) {
                    failed(out, sig, label, format!("Gagal DROP lama: {}", pg::pg_err(e)));
                    continue;
                }
            } else {
                skipped(out, sig, label);
                continue;
            }
        }
        let target_q = format!("{}.{}", qi(&spec.tgt_db), qi(&name));
        let sql = def.replacen(&format!("{qname}("), &format!("{target_q}("), 1);
        let mut note = String::new();
        // Dicek pada teks yang sudah memakai nama tujuan di header, sehingga hanya rujukan di dalam isi yang terhitung.
        let lower = sql.to_lowercase();
        if spec.src_db != spec.tgt_db && (lower.contains(&marker) || lower.contains(&marker_q)) {
            note = format!(" Isi merujuk schema sumber \"{}\"; periksa manual.", spec.src_db);
            refs_src.push(sig.clone());
        }
        items.push(Item { name: sig, kind: label, sql: sql.trim_end().trim_end_matches(';').to_string(), note });
    }
    Ok((items, refs_src))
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
    let rows = src
        .query(
            "SELECT c.relname::text, t.tgname::text, pg_get_triggerdef(t.oid, true), t.tgenabled::text \
             FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND NOT t.tgisinternal AND c.relkind IN ('r', 'v') AND NOT c.relispartition ORDER BY t.oid",
            &[&spec.src_db],
        )
        .map_err(pg::pg_err)?;
    for r in rows {
        let (table, name, def, enabled): (String, String, String, String) = (r.get(0), r.get(1), r.get(2), r.get(3));
        if !allowed.contains(&table) {
            continue;
        }
        let label = format!("{table}.{name}");
        if have.contains(&label) {
            if spec.existing == "drop" {
                if let Err(e) = tgt.batch_execute(&format!("DROP TRIGGER {} ON {}.{}", qi(&name), qi(&spec.tgt_db), qi(&table))) {
                    failed(out, label, "TRIGGER", format!("Gagal DROP trigger lama: {}", pg::pg_err(e)));
                    continue;
                }
            } else {
                skipped(out, label, "TRIGGER");
                continue;
            }
        }
        let mut sql = def.trim_end().trim_end_matches(';').to_string();
        // Status aktif/nonaktif sumber dipertahankan (O = aktif, D = nonaktif, R = hanya replika, A = selalu).
        let state = match enabled.as_str() {
            "D" => Some("DISABLE"),
            "R" => Some("ENABLE REPLICA"),
            "A" => Some("ENABLE ALWAYS"),
            _ => None,
        };
        if let Some(s) = state {
            sql.push_str(&format!(";\nALTER TABLE {}.{} {s} TRIGGER {}", qi(&spec.tgt_db), qi(&table), qi(&name)));
        }
        match tgt.batch_execute(&sql) {
            Ok(_) => out.push(TableResult {
                table: label,
                status: "ok".into(),
                verdict: "TRIGGER".into(),
                message: "Dibuat.".into(),
                ddl: sql,
                ..Default::default()
            }),
            Err(e) => out.push(TableResult {
                table: label,
                status: "gagal".into(),
                verdict: "TRIGGER".into(),
                message: pg::pg_err(e),
                ddl: sql,
                ..Default::default()
            }),
        }
    }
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
