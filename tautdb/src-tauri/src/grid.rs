//! Edit data langsung di grid hasil query (seperti Navicat / DBeaver / SQLyog).
//!
//! Aturan bisa-diedit (diperiksa dari METADATA KOLOM yang dikirim server, bukan menebak teks query):
//! - Semua kolom yang berasal dari tabel berasal dari SATU tabel dasar (BASE TABLE, bukan VIEW).
//! - Bukan hasil GROUP BY / DISTINCT / UNION / fungsi agregat.
//! - Kunci dan kolom lain di satu baris hasil pasti dari baris tabel yang sama (lihat `check_row_source`).
//! - Tabel punya PRIMARY KEY (atau UNIQUE yang semua kolomnya NOT NULL) dan semua kolom kunci ada di hasil.
//! - Kolom hitungan, generated, biner, dan sel yang tampil terpotong tidak bisa diedit.
//!
//! Penerapan perubahan:
//! - Satu transaksi; sesi strict mode; nilai dikirim sebagai parameter (bukan disambung ke SQL).
//! - UPDATE/DELETE memakai WHERE kunci + nilai lama kolom yang diubah (deteksi "sudah diubah orang lain")
//!   dan harus mengenai tepat 1 baris; bila tidak, seluruh perubahan di-ROLLBACK.
//! - Kunci tabel dihitung ulang di server; kunci kiriman frontend yang tidak cocok ditolak.

use crate::db::{self, fq, lit, q};
use crate::driver::Engine;
use crate::store;
use mysql::prelude::*;
use mysql::{Params, Row, Value};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default)]
pub struct ColMeta {
    pub schema: String,
    pub table: String,
    /// Alias tabel di query (membedakan self-join `barang a JOIN barang b`).
    pub alias: String,
    pub name: String,
    pub binary: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EditCol {
    /// Nama kolom di tabel (None = bukan kolom tabel, mis. hasil hitungan).
    pub name: Option<String>,
    pub editable: bool,
    pub reason: Option<String>,
    pub nullable: bool,
    pub data_type: String,
    pub auto_increment: bool,
    pub has_default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EditInfo {
    pub schema: String,
    pub table: String,
    pub key: Vec<String>,
    /// Indeks kolom hasil untuk setiap kolom kunci (urut sama dengan `key`).
    pub key_idx: Vec<usize>,
    pub columns: Vec<EditCol>,
    pub engine: String,
}

/// Kunci baris: PRIMARY KEY, atau UNIQUE pertama yang semua kolomnya NOT NULL.
pub fn table_key(conn: &mut impl Queryable, schema: &str, table: &str) -> Result<Vec<String>, String> {
    let pk = db::primary_key(conn, schema, table)?;
    if !pk.is_empty() {
        return Ok(pk);
    }
    let cols = db::columns(conn, schema, table)?;
    let idx: Vec<Row> = conn.query(format!("SHOW INDEX FROM {}", fq(schema, table))).map_err(db::err)?;
    let mut uniques: Vec<(String, Vec<String>)> = Vec::new();
    for r in &idx {
        let get = |n: &str| r.get_opt::<Option<String>, _>(n).and_then(|x| x.ok()).flatten();
        if get("Non_unique").as_deref() != Some("0") {
            continue;
        }
        let key = get("Key_name").unwrap_or_default();
        let col = get("Column_name").unwrap_or_default();
        match uniques.iter_mut().find(|(k, _)| *k == key) {
            Some((_, c)) => c.push(col),
            None => uniques.push((key, vec![col])),
        }
    }
    uniques.into_iter().find(|(_, cs)| cs.iter().all(|c| cols.iter().any(|x| x.name == *c && !x.nullable))).map(|(_, cs)| cs).ok_or_else(
        || {
            tr!(
                "Tabel {table} tidak punya PRIMARY KEY / UNIQUE NOT NULL — baris tidak bisa diidentifikasi dengan aman.",
                "Table {table} has no PRIMARY KEY / UNIQUE NOT NULL — rows cannot be identified safely."
            )
        },
    )
}

/// Token SQL sederhana untuk membaca bentuk FROM: kata (huruf besar), `(`, `)`, `,`.
/// Identifier ber-quote dan nama setelah titik menjadi `"x"` agar tidak dikira kata kunci; string & komentar dibuang.
/// None = teks tidak bisa dipastikan (quote/komentar tidak ditutup, komentar yang dieksekusi MySQL).
fn tokens(stmt: &str, engine: Engine) -> Option<Vec<String>> {
    let my = matches!(engine, Engine::MariaDb | Engine::MySql);
    let pg = engine == Engine::Postgres;
    let ch: Vec<char> = stmt.chars().collect();
    let at = |i: usize| ch.get(i).copied().unwrap_or('\0');
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < ch.len() {
        let c = ch[i];
        let dash_comment = c == '-' && at(i + 1) == '-' && (!my || at(i + 2) == '\0' || at(i + 2).is_whitespace());
        if dash_comment || (my && c == '#') {
            while i < ch.len() && ch[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && at(i + 1) == '*' {
            if my && (at(i + 2) == '!' || (at(i + 2) == 'M' && at(i + 3) == '!')) {
                return None;
            }
            let mut depth = 1;
            i += 2;
            while depth > 0 {
                if i >= ch.len() {
                    return None;
                }
                if ch[i] == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                } else if pg && ch[i] == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        } else if matches!(c, '\'' | '"' | '`') {
            // PostgreSQL: backslash hanya berarti escape di E'…'.
            let e_str = pg && c == '\'' && i > 0 && matches!(ch[i - 1], 'e' | 'E') && (i < 2 || !is_word(ch[i - 2]));
            let escapes = (my && c != '`') || e_str;
            i += 1;
            loop {
                if i >= ch.len() {
                    return None;
                }
                // `\x` (bila backslash escape) dan quote ganda: lewati dua karakter.
                if (escapes && ch[i] == '\\') || (ch[i] == c && at(i + 1) == c) {
                    i += 2;
                } else if ch[i] == c {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            out.push("\"x\"".into());
        } else if pg && c == '$' && (at(i + 1) == '$' || at(i + 1).is_alphabetic() || at(i + 1) == '_') {
            let tag_end = (i + 1..ch.len()).find(|&j| !is_word(ch[j]))?;
            if ch[tag_end] != '$' {
                return None;
            }
            let tag = &ch[i..=tag_end];
            let close = (tag_end + 1..ch.len()).find(|&j| ch[j..].starts_with(tag))?;
            i = close + tag.len();
            out.push("\"x\"".into());
        } else if is_word(c) {
            let start = i;
            while i < ch.len() && (is_word(ch[i]) || ch[i] == '$') {
                i += 1;
            }
            let after_dot = start > 0 && ch[start - 1] == '.';
            out.push(if after_dot { "\"x\"".into() } else { ch[start..i].iter().collect::<String>().to_uppercase() });
        } else {
            if matches!(c, '(' | ')' | ',') {
                out.push(c.to_string());
            }
            i += 1;
        }
    }
    Some(out)
}

/// Bentuk sumber baris sebuah SELECT.
#[derive(Debug, Default, PartialEq)]
struct FromShape {
    /// FROM terluar memuat lebih dari satu tabel (koma / JOIN).
    many: bool,
    /// Subquery di FROM memuat lebih dari satu tabel, atau subquery di daftar kolomnya.
    nested_many: bool,
    /// Ada subquery di daftar kolom.
    scalar_sub: bool,
}

/// Indeks `)` pasangan dari `(` di `open`.
fn close_paren(t: &[String], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, x) in t.iter().enumerate().skip(open) {
        match x.as_str() {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn select_shape(t: &[String]) -> Option<FromShape> {
    let mut i = 0;
    let mut shape = FromShape::default();
    while i < t.len() && t[i] != "FROM" {
        if t[i] == "(" {
            let end = close_paren(t, i)?;
            shape.scalar_sub |= t[i..end].iter().any(|x| x == "SELECT");
            i = end;
        }
        i += 1;
    }
    let items = from_shape(t.get(i + 1..).unwrap_or(&[]))?;
    Some(FromShape { scalar_sub: shape.scalar_sub, ..items })
}

/// Isi klausa FROM, sampai kata kunci klausa berikutnya.
fn from_shape(t: &[String]) -> Option<FromShape> {
    let mut shape = FromShape::default();
    let mut i = 0;
    while i < t.len() {
        let prev = if i == 0 { "," } else { t[i - 1].as_str() };
        match t[i].as_str() {
            // `USE INDEX FOR ORDER BY (…)` bukan akhir FROM.
            "WHERE" | "GROUP" | "HAVING" | "ORDER" | "LIMIT" | "UNION" | "EXCEPT" | "INTERSECT" if prev != "FOR" => break,
            "FOR" if matches!(t.get(i + 1).map(String::as_str), Some("UPDATE" | "SHARE" | "NO" | "KEY")) => break,
            "," => shape.many = true,
            w if w.ends_with("JOIN") && prev != "FOR" => shape.many = true,
            "(" => {
                let end = close_paren(t, i)?;
                if prev == "," || prev == "LATERAL" || prev == "ONLY" || prev.ends_with("JOIN") {
                    let inner = &t[i + 1..end];
                    let s = match inner.first().map(String::as_str) {
                        Some("SELECT") => select_shape(inner)?,
                        Some("WITH") => return None,
                        _ => from_shape(inner)?,
                    };
                    shape.nested_many |= s.many || s.nested_many || s.scalar_sub;
                }
                i = end;
            }
            ")" => return None,
            _ => {}
        }
        i += 1;
    }
    Some(shape)
}

/// Tolak edit bila kunci dan kolom di satu baris hasil bisa berasal dari baris tabel yang BERBEDA (self-join, subquery).
/// Metadata kolom saja tidak cukup: PostgreSQL & SQLite tidak menyertakan alias tabel, dan MariaDB/MySQL menghilangkannya
/// untuk subquery di FROM. Bila bentuk query tidak bisa dipastikan, hasil dianggap hanya-baca.
pub fn check_row_source(stmt: &str, engine: Engine) -> Result<(), String> {
    let my = matches!(engine, Engine::MariaDb | Engine::MySql);
    let safe = tokens(stmt, engine).and_then(|t| select_shape(&t)).is_some_and(|s| {
        // MariaDB/MySQL: alias di FROM terluar ada di metadata, jadi sudah dibedakan oleh `edit_info`.
        // SQLite: metadata subquery di daftar kolom menunjuk kolom tabel di dalam subquery.
        !s.nested_many && (my || !s.many) && !(engine == Engine::Sqlite && s.scalar_sub)
    });
    if safe {
        return Ok(());
    }
    Err(tr!(
        "Hanya baca: kolom hasil bisa berasal dari baris tabel yang berbeda (beberapa tabel atau subquery).",
        "Read-only: result columns may come from different table rows (multiple tables or a subquery)."
    ))
}

pub fn edit_info(conn: &mut impl Queryable, stmt: &str, cur_db: &str, meta: &[ColMeta]) -> Result<EditInfo, String> {
    let c = crate::query::classify(stmt);
    let words: Vec<String> = stmt.split(|ch: char| !ch.is_alphanumeric() && ch != '_').map(|w| w.to_uppercase()).collect();
    if c.kind != "read" || words.iter().find(|w| !w.is_empty()).map(String::as_str) != Some("SELECT") {
        return Err(tr!("Hanya hasil SELECT yang bisa diedit.", "Only SELECT results can be edited."));
    }
    for (w, why) in [
        ("GROUP", tr!("hasil GROUP BY", "GROUP BY result")),
        ("DISTINCT", tr!("hasil DISTINCT", "DISTINCT result")),
        ("UNION", tr!("hasil UNION", "UNION result")),
        ("HAVING", tr!("hasil HAVING", "HAVING result")),
        ("COUNT", tr!("berisi fungsi agregat", "contains an aggregate function")),
        ("SUM", tr!("berisi fungsi agregat", "contains an aggregate function")),
        ("AVG", tr!("berisi fungsi agregat", "contains an aggregate function")),
        ("GROUP_CONCAT", tr!("berisi fungsi agregat", "contains an aggregate function")),
    ] {
        if words.iter().any(|x| x == w) {
            return Err(tr!("Hanya baca: {why}.", "Read-only: {why}."));
        }
    }
    let mut tables: Vec<(String, String, String)> = meta
        .iter()
        .filter(|m| !m.table.is_empty())
        .map(|m| (if m.schema.is_empty() { cur_db.to_string() } else { m.schema.clone() }, m.table.clone(), m.alias.clone()))
        .collect();
    tables.sort();
    tables.dedup();
    let (schema, table, alias) = match tables.as_slice() {
        [] => return Err(tr!("Hanya baca: hasil tidak berasal dari tabel.", "Read-only: the result does not come from a table.")),
        [one] => one.clone(),
        _ => {
            return Err(tr!(
                "Hanya baca: hasil berasal dari lebih dari satu tabel (JOIN).",
                "Read-only: the result comes from more than one table (JOIN)."
            ))
        }
    };
    if words.iter().any(|w| w == "JOIN") {
        return Err(tr!("Hanya baca: query memakai JOIN.", "Read-only: the query uses JOIN."));
    }
    check_row_source(stmt, Engine::MariaDb)?;
    if schema.is_empty() {
        return Err(tr!("Hanya baca: pilih database terlebih dahulu.", "Read-only: select a database first."));
    }
    let tt: Option<(String, Option<String>)> = conn
        .exec_first("SELECT TABLE_TYPE, ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?", (&schema, &table))
        .map_err(db::err)?;
    let (ttype, engine) = tt.ok_or_else(|| tr!("Hanya baca: tabel asal tidak ditemukan.", "Read-only: source table not found."))?;
    if ttype != "BASE TABLE" {
        return Err(tr!(
            "Hanya baca: hasil dari VIEW {table} — edit di tabel asalnya.",
            "Read-only: result of VIEW {table} — edit its base table instead."
        ));
    }
    let key = table_key(conn, &schema, &table).map_err(|e| tr!("Hanya baca: {e}", "Read-only: {e}"))?;
    let tcols = db::columns(conn, &schema, &table)?;
    let mut key_idx = Vec::new();
    for k in &key {
        let pos = meta.iter().position(|m| m.table == table && m.alias == alias && m.name.eq_ignore_ascii_case(k));
        match pos {
            Some(p) => key_idx.push(p),
            None => {
                return Err(tr!(
                    "Hanya baca: kolom kunci `{k}` tidak ada di hasil — tambahkan ke SELECT untuk mengedit.",
                    "Read-only: key column `{k}` is not in the result — add it to SELECT to edit."
                ))
            }
        }
    }
    let columns = meta
        .iter()
        .map(|m| {
            let tc = if m.table == table { tcols.iter().find(|c| c.name.eq_ignore_ascii_case(&m.name)) } else { None };
            match tc {
                None => EditCol {
                    name: None,
                    editable: false,
                    reason: Some(tr!("kolom hasil hitungan / ekspresi", "computed column / expression")),
                    nullable: true,
                    data_type: String::new(),
                    auto_increment: false,
                    has_default: true,
                },
                Some(tc) => {
                    let reason = if tc.is_generated() {
                        Some(tr!("generated column (dihitung server)", "generated column (computed by the server)"))
                    } else if m.binary || tc.class == "bin" {
                        Some(tr!("data biner", "binary data"))
                    } else {
                        None
                    };
                    EditCol {
                        name: Some(tc.name.clone()),
                        editable: reason.is_none(),
                        reason,
                        nullable: tc.nullable,
                        data_type: tc.col_type.clone(),
                        auto_increment: tc.is_auto_increment(),
                        has_default: tc.default.is_some() || tc.nullable || tc.is_auto_increment(),
                    }
                }
            }
        })
        .collect();
    Ok(EditInfo { schema, table, key, key_idx, columns, engine: engine.unwrap_or_default() })
}

/// Metadata bisa-diedit langsung untuk tab Data sebuah tabel dasar (tanpa parsing teks query SELECT).
pub fn table_edit_info(conn: &mut impl Queryable, schema: &str, table: &str, col_infos: &[db::ColInfo]) -> Result<EditInfo, String> {
    if schema.trim().is_empty() {
        return Err(tr!("Hanya baca: pilih database terlebih dahulu.", "Read-only: select a database first."));
    }
    let tt: Option<(String, Option<String>)> = conn
        .exec_first("SELECT TABLE_TYPE, ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?", (schema, table))
        .map_err(db::err)?;
    let (ttype, engine) = tt.ok_or_else(|| tr!("Hanya baca: tabel asal tidak ditemukan.", "Read-only: source table not found."))?;
    if ttype != "BASE TABLE" {
        return Err(tr!(
            "Hanya baca: hasil dari VIEW {table} — edit di tabel asalnya.",
            "Read-only: result of VIEW {table} — edit its base table instead."
        ));
    }
    let key = table_key(conn, schema, table).map_err(|e| tr!("Hanya baca: {e}", "Read-only: {e}"))?;
    let mut key_idx = Vec::new();
    for k in &key {
        let pos = col_infos.iter().position(|c| c.name.eq_ignore_ascii_case(k));
        match pos {
            Some(p) => key_idx.push(p),
            None => {
                return Err(tr!(
                    "Hanya baca: kolom kunci `{k}` tidak ditemukan di kolom tabel.",
                    "Read-only: key column `{k}` not found among the table's columns."
                ))
            }
        }
    }
    let columns = col_infos
        .iter()
        .map(|tc| {
            let reason = if tc.is_generated() {
                Some(tr!("generated column (dihitung server)", "generated column (computed by the server)"))
            } else if tc.class == "bin" {
                Some(tr!("data biner", "binary data"))
            } else {
                None
            };
            EditCol {
                name: Some(tc.name.clone()),
                editable: reason.is_none(),
                reason,
                nullable: tc.nullable,
                data_type: tc.col_type.clone(),
                auto_increment: tc.is_auto_increment(),
                has_default: tc.default.is_some() || tc.nullable || tc.is_auto_increment(),
            }
        })
        .collect();
    Ok(EditInfo { schema: schema.to_string(), table: table.to_string(), key, key_idx, columns, engine: engine.unwrap_or_default() })
}

// --------------------------------------------------------------------------
// Penerapan perubahan
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct Change {
    /// "update" | "insert" | "delete"
    pub op: String,
    /// Nilai kunci baris asli (urut sama dengan spec.key). Kosong untuk insert.
    #[serde(default)]
    pub key: Vec<Option<String>>,
    /// Kolom yang diisi: (nama, nilai baru).
    #[serde(default)]
    pub set: Vec<(String, Option<String>)>,
    /// Nilai lama kolom yang diubah — untuk mendeteksi perubahan oleh orang lain.
    #[serde(default)]
    pub orig: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct GridSpec {
    pub conn_id: String,
    pub schema: String,
    pub table: String,
    pub key: Vec<String>,
    pub changes: Vec<Change>,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub session: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct GridResult {
    pub statements: Vec<String>,
    pub warnings: Vec<String>,
    pub needs_confirm: bool,
    pub applied: usize,
    pub inserted_ids: Vec<u64>,
}

struct Stmt {
    sql: String,
    params: Vec<Value>,
    display: String,
}

fn val(v: &Option<String>) -> Value {
    match v {
        None => Value::NULL,
        Some(s) => Value::Bytes(s.as_bytes().to_vec()),
    }
}
fn show(v: &Option<String>) -> String {
    v.as_ref().map(|s| lit(s)).unwrap_or_else(|| "NULL".into())
}

pub fn apply(spec: &GridSpec) -> Result<GridResult, String> {
    if spec.changes.is_empty() {
        return Err("Tidak ada perubahan.".into());
    }
    let cfg = store::get(&spec.conn_id)?;
    match cfg.engine_kind() {
        crate::driver::Engine::Postgres => return crate::driver::pg::grid_apply(&cfg, spec),
        crate::driver::Engine::Sqlite => return crate::driver::sqlite::grid_apply(&cfg, spec),
        crate::driver::Engine::MariaDb | crate::driver::Engine::MySql => {}
    }
    let open_session = spec.session.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(sess) = open_session {
        return crate::query::with_open_tx(sess, &spec.conn_id, |sc| match sc {
            crate::query::SessionConn::MySql(conn) => apply_mysql_on_conn(conn, spec, true),
            _ => Err("Sesi transaksi terbuka tidak cocok dengan koneksi MySQL/MariaDB.".into()),
        });
    }
    let mut conn = db::connect_found_rows(&cfg)?;
    apply_mysql_on_conn(&mut conn, spec, false)
}

/// Ambil angka "Rows matched" dari info string server (`Rows matched: 1  Changed: 0  Warnings: 0`).
fn parse_rows_matched(info: &str) -> Option<u64> {
    let rest = info.split("Rows matched:").nth(1)?;
    rest.split_whitespace().next()?.parse().ok()
}

/// Jumlah baris yang COCOK dengan WHERE pada statement terakhir.
/// Sesi transaksi Query Editor dibuka tanpa CLIENT_FOUND_ROWS, sehingga `affected_rows()` untuk UPDATE
/// bernilai 0 bila nilai baru sama dengan nilai lama (mis. `1` → `1.00` pada DECIMAL). Info string server
/// selalu memuat jumlah baris yang cocok, jadi dipakai lebih dulu agar hasilnya sama dengan koneksi FOUND_ROWS.
fn matched_rows(conn: &mysql::Conn) -> u64 {
    parse_rows_matched(&conn.info_str()).unwrap_or_else(|| conn.affected_rows())
}

fn apply_mysql_on_conn(conn: &mut mysql::Conn, spec: &GridSpec, in_open_tx: bool) -> Result<GridResult, String> {
    // Validasi ulang di server: tabel, kunci, kolom.
    let key = table_key(conn, &spec.schema, &spec.table)?;
    if key != spec.key {
        return Err("Kunci tabel berubah sejak data dimuat. Jalankan ulang query.".into());
    }
    let cols = db::columns(conn, &spec.schema, &spec.table)?;
    let col = |n: &str| cols.iter().find(|c| c.name == n).ok_or_else(|| format!("Kolom `{n}` tidak ada di tabel {}.", spec.table));
    let engine = db::table_engine(conn, &spec.schema, &spec.table)?;
    let target = fq(&spec.schema, &spec.table);

    let key_where = |kv: &[Option<String>], params: &mut Vec<Value>, disp: &mut Vec<String>| -> Result<String, String> {
        if kv.len() != key.len() || kv.iter().any(|v| v.is_none()) {
            return Err("Nilai kunci baris tidak lengkap.".into());
        }
        let mut parts = Vec::new();
        for (k, v) in key.iter().zip(kv) {
            parts.push(format!("{} = ?", q(k)));
            params.push(val(v));
            disp.push(format!("{} = {}", q(k), show(v)));
        }
        Ok(parts.join(" AND "))
    };

    let mut stmts: Vec<Stmt> = Vec::new();
    let (mut nu, mut ni, mut nd) = (0, 0, 0);
    for ch in &spec.changes {
        let mut params = Vec::new();
        let mut disp_where = Vec::new();
        match ch.op.as_str() {
            "update" => {
                if ch.set.is_empty() {
                    continue;
                }
                let mut sets = Vec::new();
                let mut dsets = Vec::new();
                for (n, v) in &ch.set {
                    let c = col(n)?;
                    if c.is_generated() {
                        return Err(format!("Kolom `{n}` adalah generated column."));
                    }
                    sets.push(format!("{} = ?", q(n)));
                    dsets.push(format!("{} = {}", q(n), show(v)));
                    params.push(val(v));
                }
                let w = key_where(&ch.key, &mut params, &mut disp_where)?;
                // Nilai lama (kecuali FLOAT/DOUBLE yang tidak presisi bila dibandingkan sebagai teks).
                let mut extra = String::new();
                for (n, v) in &ch.orig {
                    let c = col(n)?;
                    if matches!(c.data_type.as_str(), "float" | "double" | "real") {
                        continue;
                    }
                    extra.push_str(&format!(" AND {} <=> ?", q(n)));
                    params.push(val(v));
                }
                stmts.push(Stmt {
                    sql: format!("UPDATE {target} SET {} WHERE {w}{extra} LIMIT 1", sets.join(", ")),
                    params,
                    display: format!("UPDATE {target} SET {} WHERE {} LIMIT 1", dsets.join(", "), disp_where.join(" AND ")),
                });
                nu += 1;
            }
            "insert" => {
                let mut names = Vec::new();
                let mut dvals = Vec::new();
                for (n, v) in &ch.set {
                    let c = col(n)?;
                    if c.is_generated() {
                        continue;
                    }
                    names.push(q(n));
                    dvals.push(show(v));
                    params.push(val(v));
                }
                let marks = vec!["?"; names.len()].join(", ");
                stmts.push(Stmt {
                    sql: format!("INSERT INTO {target} ({}) VALUES ({marks})", names.join(", ")),
                    params,
                    display: format!("INSERT INTO {target} ({}) VALUES ({})", names.join(", "), dvals.join(", ")),
                });
                ni += 1;
            }
            "delete" => {
                let w = key_where(&ch.key, &mut params, &mut disp_where)?;
                stmts.push(Stmt {
                    sql: format!("DELETE FROM {target} WHERE {w} LIMIT 1"),
                    params,
                    display: format!("DELETE FROM {target} WHERE {} LIMIT 1", disp_where.join(" AND ")),
                });
                nd += 1;
            }
            other => return Err(format!("Operasi '{other}' tidak dikenal.")),
        }
    }

    let transactional = engine.eq_ignore_ascii_case("InnoDB");
    let mut res = GridResult { statements: stmts.iter().map(|s| s.display.clone()).collect(), ..Default::default() };
    res.warnings.push(format!("{nu} baris diubah, {ni} baris ditambah, {nd} baris dihapus di {}.{}.", spec.schema, spec.table));
    if in_open_tx && transactional {
        res.warnings.push(
            "Diterapkan dalam transaksi terbuka — perubahan baru permanen setelah Commit dan bisa dibatalkan dengan Rollback.".into(),
        );
    }
    if nd > 0 {
        res.warnings.push(format!("{nd} baris akan DIHAPUS permanen."));
    }
    if !transactional {
        res.warnings.push(format!(
            "Tabel ber-engine {engine} (non-transaksional): bila gagal di tengah, perubahan yang sudah berhasil TIDAK bisa dibatalkan."
        ));
    }
    if !spec.confirmed {
        res.needs_confirm = true;
        return Ok(res);
    }

    db::enforce_strict(conn)?;
    if in_open_tx {
        conn.query_drop("SAVEPOINT tautdb_grid").map_err(db::err)?;
    } else {
        conn.query_drop("START TRANSACTION").map_err(db::err)?;
    }
    for (i, s) in stmts.iter().enumerate() {
        let r = conn.exec_drop(&s.sql, Params::Positional(s.params.clone()));
        let fail = match r {
            Err(e) => Some(format!("Perubahan #{} gagal: {e}\n{}", i + 1, s.display)),
            Ok(_) if matched_rows(conn) != 1 => {
                Some(format!("Perubahan #{}: baris tidak ditemukan atau SUDAH DIUBAH orang lain sejak data dimuat.\n{}", i + 1, s.display))
            }
            Ok(_) => None,
        };
        if let Some(msg) = fail {
            if in_open_tx {
                let _ = conn.query_drop("ROLLBACK TO SAVEPOINT tautdb_grid");
                let _ = conn.query_drop("RELEASE SAVEPOINT tautdb_grid");
            } else {
                let _ = conn.query_drop("ROLLBACK");
            }
            return Err(if in_open_tx && transactional {
                format!("{msg}\n\nBatch perubahan ini dibatalkan (SAVEPOINT ROLLBACK); transaksi Anda tetap terbuka.")
            } else if transactional {
                format!("{msg}\n\nSemua perubahan dibatalkan (ROLLBACK) — data tetap seperti semula. Jalankan ulang query untuk memuat data terbaru.")
            } else {
                format!("{msg}\n\nPERHATIAN: tabel {engine} non-transaksional — {i} perubahan sebelumnya SUDAH tersimpan.")
            });
        }
        if s.sql.starts_with("INSERT") {
            res.inserted_ids.push(conn.last_insert_id());
        }
        res.applied += 1;
    }
    if in_open_tx {
        conn.query_drop("RELEASE SAVEPOINT tautdb_grid").map_err(db::err)?;
    } else {
        conn.query_drop("COMMIT").map_err(db::err)?;
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::{check_row_source, parse_rows_matched};
    use crate::driver::Engine::{self, MariaDb, Postgres, Sqlite};

    #[test]
    fn row_source_only_one_table_row() {
        let ok = |sql: &str, e: Engine| assert!(check_row_source(sql, e).is_ok(), "{e:?} harus bisa diedit: {sql}");
        let no = |sql: &str, e: Engine| assert!(check_row_source(sql, e).is_err(), "{e:?} harus hanya-baca: {sql}");
        for e in [MariaDb, Postgres, Sqlite] {
            ok("SELECT id, nama FROM t", e);
            ok("SELECT id, nama FROM t WHERE a IN (1, 2) ORDER BY a, b LIMIT 5", e);
            ok("SELECT id, 'a, b FROM x, (' AS s FROM t /* , u ( */ WHERE a = 1 -- , (", e);
            ok("SELECT id, nama FROM (SELECT id, nama FROM t WHERE a > 1 ORDER BY a, b) x", e);
            ok("SELECT id FROM t WHERE id IN (SELECT b.id FROM t b, t c)", e);
            ok("SELECT id, EXTRACT(YEAR FROM tgl), nama FROM t", e);
            no("SELECT x.id, x.nama FROM (SELECT a.id, b.nama FROM t a, t b) x", e);
            no("SELECT x.id FROM ((SELECT a.id, b.nama FROM t a, t b)) x", e);
            no("SELECT * FROM (SELECT a.id, (SELECT b.nama FROM t b LIMIT 1) AS nama FROM t a) x", e);
            no("SELECT a.id, b.nama FROM (t a, t b)", e);
            no("SELECT id FROM (SELECT id FROM t", e);
        }
        for e in [Postgres, Sqlite] {
            no("SELECT a.id, b.nama FROM t a, t b", e);
            no("SELECT a.id, b.nama FROM t a /* x */ , t b", e);
        }
        ok("SELECT a.id, a.nama FROM t a, u b", MariaDb); // dibedakan lewat alias di metadata
        ok("SELECT id FROM t USE INDEX FOR ORDER BY (a, b) LIMIT 5, 10", MariaDb);
        ok("SELECT id, 'it\\'s (' FROM t", MariaDb);
        no("SELECT id FROM t /*! , t b */", MariaDb);
        ok("SELECT id, E'it\\'s (' , $q$ FROM (, $q$ FROM t FOR UPDATE", Postgres);
        ok("SELECT id, (SELECT b.nama FROM t b LIMIT 1) FROM t", Postgres);
        no("SELECT id, (SELECT b.nama FROM t b LIMIT 1) AS nama FROM t", Sqlite);
    }

    #[test]
    fn rows_matched_from_server_info() {
        assert_eq!(parse_rows_matched("Rows matched: 1  Changed: 0  Warnings: 0"), Some(1));
        assert_eq!(parse_rows_matched("Rows matched: 12  Changed: 3  Warnings: 1"), Some(12));
        assert_eq!(parse_rows_matched(""), None);
        assert_eq!(parse_rows_matched("Records: 1  Duplicates: 0  Warnings: 0"), None);
    }
}
