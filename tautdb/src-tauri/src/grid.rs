//! Edit data langsung di grid hasil query (seperti Navicat / DBeaver / SQLyog).
//!
//! Aturan bisa-diedit (diperiksa dari METADATA KOLOM yang dikirim server, bukan menebak teks query):
//! - Kolom berasal dari tabel dasar (BASE TABLE, bukan VIEW). Untuk JOIN, setiap tabel menjadi satu "sumber"
//!   (`EditSource`); pengguna memilih SATU tabel yang diedit, dan hanya UPDATE yang diizinkan (`update_only`).
//! - Bukan hasil GROUP BY / DISTINCT / UNION / fungsi agregat.
//! - Kunci dan kolom lain di satu baris hasil pasti dari baris tabel yang sama (lihat `RowSources`).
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

/// Satu tabel yang muncul di hasil query. `info` None = tidak bisa diedit, alasannya di `reason`.
#[derive(Debug, Clone, Serialize)]
pub struct EditSource {
    pub label: String,
    pub info: Option<EditInfo>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct EditSet {
    pub sources: Vec<EditSource>,
    /// Query menggabungkan beberapa tabel: hanya UPDATE yang boleh.
    pub join: bool,
}

impl EditSet {
    pub fn push(&mut self, label: String, info: Result<EditInfo, String>) {
        let (info, reason) = match info {
            Ok(i) => (Some(i), None),
            Err(e) => (None, Some(e)),
        };
        self.sources.push(EditSource { label, info, reason });
    }

    /// Alasan hanya-baca bila tidak ada satu pun tabel yang bisa diedit.
    pub fn read_only_reason(&self) -> Option<String> {
        if self.sources.iter().any(|s| s.info.is_some()) {
            return None;
        }
        let why = match self.sources.as_slice() {
            [] => tr!("hasil tidak berasal dari tabel.", "the result does not come from a table."),
            [one] => one.reason.clone().unwrap_or_default(),
            many => many.iter().map(|s| format!("{}: {}", s.label, s.reason.as_deref().unwrap_or(""))).collect::<Vec<_>>().join(" "),
        };
        Some(tr!("Hanya baca: {why}", "Read-only: {why}"))
    }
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

/// Token SQL sederhana untuk membaca bentuk FROM.
#[derive(Debug)]
struct Tok {
    /// Kata (huruf besar) atau tanda `(` `)` `,` `.` `*`. Teks ber-quote dan nama setelah titik menjadi `"x"`
    /// agar tidak dikira kata kunci.
    k: String,
    /// Teks aslinya tanpa quote (nama tabel).
    name: String,
}

/// None = teks tidak bisa dipastikan (quote/komentar tidak ditutup, komentar yang dieksekusi MySQL, escape ODBC `{…}`).
fn tokens(stmt: &str, engine: Engine) -> Option<Vec<Tok>> {
    let my = matches!(engine, Engine::MariaDb | Engine::MySql);
    let pg = engine == Engine::Postgres;
    let ch: Vec<char> = stmt.chars().collect();
    let at = |i: usize| ch.get(i).copied().unwrap_or('\0');
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out: Vec<Tok> = Vec::new();
    let quoted = |name: String| Tok { k: "\"x\"".into(), name };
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
        } else if matches!(c, '\'' | '"' | '`') || (c == '[' && engine == Engine::Sqlite) {
            // PostgreSQL: backslash hanya berarti escape di E'…'.
            let e_str = pg && c == '\'' && i > 0 && matches!(ch[i - 1], 'e' | 'E') && (i < 2 || !is_word(ch[i - 2]));
            let escapes = (my && c != '`') || e_str;
            let close = if c == '[' { ']' } else { c };
            let mut name = String::new();
            i += 1;
            loop {
                if i >= ch.len() {
                    return None;
                }
                // `\x` (bila backslash escape) dan quote ganda: lewati dua karakter.
                if (escapes && ch[i] == '\\') || (ch[i] == close && at(i + 1) == close) {
                    name.push(at(i + 1));
                    i += 2;
                } else if ch[i] == close {
                    i += 1;
                    break;
                } else {
                    name.push(ch[i]);
                    i += 1;
                }
            }
            out.push(quoted(name));
        } else if pg && c == '$' && (at(i + 1) == '$' || at(i + 1).is_alphabetic() || at(i + 1) == '_') {
            let tag_end = (i + 1..ch.len()).find(|&j| !is_word(ch[j]))?;
            if ch[tag_end] != '$' {
                return None;
            }
            let tag = &ch[i..=tag_end];
            let close = (tag_end + 1..ch.len()).find(|&j| ch[j..].starts_with(tag))?;
            i = close + tag.len();
            out.push(quoted(String::new()));
        } else if is_word(c) {
            let start = i;
            while i < ch.len() && (is_word(ch[i]) || ch[i] == '$') {
                i += 1;
            }
            let name: String = ch[start..i].iter().collect();
            let after_dot = out.last().is_some_and(|t| t.k == ".");
            out.push(if after_dot { quoted(name) } else { Tok { k: name.to_uppercase(), name } });
        } else if c == '{' {
            return None;
        } else {
            if matches!(c, '(' | ')' | ',' | '.' | '*') {
                out.push(Tok { k: c.into(), name: String::new() });
            }
            i += 1;
        }
    }
    Some(out)
}

/// Tabel yang dibaca klausa FROM (termasuk subquery di dalamnya).
///
/// Metadata kolom saja tidak cukup untuk memastikan kunci dan kolom di satu baris hasil berasal dari baris tabel yang
/// SAMA: PostgreSQL & SQLite tidak menyertakan alias tabel, dan MariaDB/MySQL menghilangkannya untuk subquery di FROM.
#[derive(Debug, Default)]
pub struct RowSources {
    /// Nama tabel/view di FROM, satu entri per kemunculan.
    pub names: Vec<SourceName>,
    /// Lebih dari satu sumber baris (koma / JOIN).
    pub many: bool,
    /// Subquery di FROM yang menggabungkan beberapa tabel.
    nested_many: bool,
    /// Subquery di daftar kolom: terluar / di dalam subquery FROM.
    scalar_sub: bool,
    nested_scalar: bool,
}

#[derive(Debug, PartialEq)]
pub struct SourceName {
    pub schema: Option<String>,
    pub name: String,
    /// Berada di dalam subquery FROM.
    nested: bool,
}

impl RowSources {
    /// Tolak bila satu baris hasil bisa memuat beberapa baris dari tabel ini tanpa bisa dibedakan.
    pub fn check_table(&self, table: &str, engine: Engine) -> Result<(), String> {
        let hits: Vec<bool> = self.names.iter().filter(|n| n.name.to_lowercase() == table.to_lowercase()).map(|n| n.nested).collect();
        let clear = match engine {
            // Alias di FROM terluar ada di metadata; hanya kemunculan di subquery yang tidak bisa dibedakan.
            Engine::MariaDb | Engine::MySql => hits.len() <= 1 || !hits.contains(&true),
            _ => hits.len() == 1,
        };
        if clear {
            return Ok(());
        }
        Err(tr!(
            "tabel ini dipakai lebih dari sekali atau tidak langsung, sehingga baris asalnya tidak bisa dipastikan.",
            "this table is used more than once or indirectly, so its source row cannot be determined."
        ))
    }
}

/// Indeks `)` pasangan dari `(` di `open`.
fn close_paren(t: &[Tok], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, x) in t.iter().enumerate().skip(open) {
        match x.k.as_str() {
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

/// Kumpulkan sumber baris sebuah SELECT. Hasil: apakah FROM-nya memuat lebih dari satu sumber.
fn scan_select(t: &[Tok], nested: bool, out: &mut RowSources) -> Option<bool> {
    let mut i = 0;
    while i < t.len() && t[i].k != "FROM" {
        if t[i].k == "(" {
            let end = close_paren(t, i)?;
            if t[i..end].iter().any(|x| x.k == "SELECT") {
                *(if nested { &mut out.nested_scalar } else { &mut out.scalar_sub }) = true;
            }
            i = end;
        }
        i += 1;
    }
    scan_from(t.get(i + 1..).unwrap_or(&[]), nested, out)
}

/// Isi klausa FROM, sampai kata kunci klausa berikutnya.
fn scan_from(t: &[Tok], nested: bool, out: &mut RowSources) -> Option<bool> {
    let key = |i: usize| t.get(i).map(|x| x.k.as_str()).unwrap_or("");
    let mut many = false;
    let mut i = 0;
    while i < t.len() {
        let prev = if i == 0 { "," } else { key(i - 1) };
        let item_start = matches!(prev, "," | "LATERAL" | "ONLY") || (prev.ends_with("JOIN") && (i < 2 || key(i - 2) != "FOR"));
        match key(i) {
            // `USE INDEX FOR ORDER BY (…)` bukan akhir FROM.
            "WHERE" | "GROUP" | "HAVING" | "ORDER" | "LIMIT" | "UNION" | "EXCEPT" | "INTERSECT" if prev != "FOR" => break,
            "FOR" if matches!(key(i + 1), "UPDATE" | "SHARE" | "NO" | "KEY") => break,
            "," => many = true,
            w if w.ends_with("JOIN") && prev != "FOR" => many = true,
            "(" => {
                let end = close_paren(t, i)?;
                if item_start {
                    let inner = &t[i + 1..end];
                    match inner.first().map(|x| x.k.as_str()) {
                        Some("SELECT") => out.nested_many |= scan_select(inner, true, out)?,
                        Some("WITH") => return None,
                        // `(a JOIN b ON …)`: masih FROM yang sama.
                        _ => many |= scan_from(inner, nested, out)?,
                    }
                }
                i = end;
            }
            ")" => return None,
            "LATERAL" | "ONLY" => {}
            _ if item_start => {
                let mut schema = None;
                while key(i + 1) == "." {
                    schema = Some(t[i].name.clone());
                    i += 2;
                }
                let tok = t.get(i)?;
                // `f(…)` adalah fungsi tabel; kolomnya tidak punya tabel asal.
                if key(i + 1) != "(" {
                    out.names.push(SourceName { schema, name: tok.name.clone(), nested });
                }
            }
            _ => {}
        }
        i += 1;
    }
    out.many |= many;
    Some(many)
}

/// Pemeriksaan teks query yang berlaku untuk semua engine. Err = seluruh hasil hanya-baca.
pub fn row_sources(stmt: &str, engine: Engine) -> Result<RowSources, String> {
    let c = crate::query::classify(stmt);
    let words: Vec<String> = stmt.split(|ch: char| !ch.is_alphanumeric() && ch != '_').map(|w| w.to_uppercase()).collect();
    if c.kind != "read" || words.iter().find(|w| !w.is_empty()).map(String::as_str) != Some("SELECT") {
        return Err(tr!("Hanya hasil SELECT yang bisa diedit.", "Only SELECT results can be edited."));
    }
    let agg = || tr!("berisi fungsi agregat", "contains an aggregate function");
    for (w, why) in [
        ("GROUP", tr!("hasil GROUP BY", "GROUP BY result")),
        ("DISTINCT", tr!("hasil DISTINCT", "DISTINCT result")),
        ("UNION", tr!("hasil UNION", "UNION result")),
        ("HAVING", tr!("hasil HAVING", "HAVING result")),
        ("COUNT", agg()),
        ("SUM", agg()),
        ("AVG", agg()),
        ("GROUP_CONCAT", agg()),
        ("STRING_AGG", agg()),
        ("ARRAY_AGG", agg()),
    ] {
        if words.iter().any(|x| x == w) {
            return Err(tr!("Hanya baca: {why}.", "Read-only: {why}."));
        }
    }
    let mut out = RowSources::default();
    let parsed = tokens(stmt, engine).and_then(|t| scan_select(&t, false, &mut out)).is_some();
    let my = matches!(engine, Engine::MariaDb | Engine::MySql);
    // SQLite: metadata subquery di daftar kolom menunjuk kolom tabel di dalam subquery itu.
    if !parsed || out.nested_scalar || (my && out.nested_many) || (engine == Engine::Sqlite && out.scalar_sub) {
        return Err(tr!(
            "Hanya baca: kolom hasil bisa berasal dari baris tabel yang berbeda (subquery).",
            "Read-only: result columns may come from different table rows (subquery)."
        ));
    }
    Ok(out)
}

/// Tabel asal kolom hasil sebagai (schema, tabel, alias), urut kemunculan.
pub fn origin_tables(meta: &[ColMeta]) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    for m in meta.iter().filter(|m| !m.table.is_empty()) {
        let t = (m.schema.clone(), m.table.clone(), m.alias.clone());
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// Info edit untuk satu tabel di hasil query. `origin` = (schema, tabel, alias) sesuai metadata kolom.
pub fn build_edit_info(
    engine: Engine,
    storage: String,
    origin: &(String, String, String),
    key: Vec<String>,
    tcols: &[db::ColInfo],
    meta: &[ColMeta],
) -> Result<EditInfo, String> {
    let (schema, table, alias) = origin;
    let same = |a: &str, b: &str| if engine == Engine::Postgres { a == b } else { a.eq_ignore_ascii_case(b) };
    let mine = |m: &ColMeta| m.schema == *schema && m.table == *table && m.alias == *alias;
    let mut key_idx = Vec::new();
    for k in &key {
        let kq = engine.quote_ident(k);
        key_idx.push(meta.iter().position(|m| mine(m) && same(&m.name, k)).ok_or_else(|| {
            tr!(
                "kolom kunci {kq} tidak ada di hasil — tambahkan ke SELECT untuk mengedit.",
                "key column {kq} is not in the result — add it to SELECT to edit."
            )
        })?);
    }
    let columns = meta
        .iter()
        .map(|m| match tcols.iter().find(|c| mine(m) && same(&c.name, &m.name)) {
            None => EditCol {
                name: None,
                editable: false,
                reason: Some(if m.table.is_empty() || mine(m) {
                    tr!("kolom hasil hitungan / ekspresi", "computed column / expression")
                } else {
                    tr!("kolom dari tabel lain", "column from another table")
                }),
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
        })
        .collect();
    Ok(EditInfo { schema: schema.clone(), table: table.clone(), key, key_idx, columns, engine: storage })
}

pub fn edit_info(conn: &mut impl Queryable, stmt: &str, cur_db: &str, meta: &[ColMeta]) -> Result<EditSet, String> {
    let src = row_sources(stmt, Engine::MariaDb)?;
    // Kolom VIEW yang dimaterialisasi (mis. di dalam subquery) tampil di metadata sebagai kolom tabel dasarnya,
    // padahal view itu bisa menggabungkan beberapa baris.
    for SourceName { schema, name, .. } in &src.names {
        let ttype: Option<String> = conn
            .exec_first(
                "SELECT TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?",
                (schema.as_deref().unwrap_or(cur_db), name),
            )
            .map_err(db::err)?;
        match ttype.as_deref() {
            Some("BASE TABLE") => {}
            None => return Err(tr!("Hanya baca: tabel asal {name} tidak ditemukan.", "Read-only: source table {name} not found.")),
            Some(_) => {
                return Err(tr!(
                    "Hanya baca: hasil dari VIEW {name} — edit di tabel asalnya.",
                    "Read-only: result of VIEW {name} — edit its base table instead."
                ))
            }
        }
    }
    let meta: Vec<ColMeta> = meta
        .iter()
        .cloned()
        .map(|mut m| {
            if m.schema.is_empty() {
                m.schema = cur_db.to_string();
            }
            m
        })
        .collect();
    let origins = origin_tables(&meta);
    let mut set = EditSet { join: src.many || origins.len() > 1, ..Default::default() };
    for o in &origins {
        let (_, table, alias) = o;
        let label = if alias.is_empty() || alias == table { table.clone() } else { format!("{table} ({alias})") };
        set.push(label, src.check_table(table, Engine::MariaDb).and_then(|_| mysql_source(conn, o, &meta)));
    }
    Ok(set)
}

fn mysql_source(conn: &mut impl Queryable, origin: &(String, String, String), meta: &[ColMeta]) -> Result<EditInfo, String> {
    let (schema, table, _) = origin;
    if schema.is_empty() {
        return Err(tr!("pilih database terlebih dahulu.", "select a database first."));
    }
    let storage = db::table_engine(conn, schema, table)?;
    let key = table_key(conn, schema, table)?;
    let tcols = db::columns(conn, schema, table)?;
    build_edit_info(Engine::MariaDb, storage, origin, key, &tcols, meta)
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
    /// Hasil JOIN: tolak tambah/hapus baris, karena satu baris hasil bukan satu baris tabel.
    #[serde(default)]
    pub update_only: bool,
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
    if spec.update_only && spec.changes.iter().any(|c| c.op != "update") {
        return Err(tr!(
            "Hasil JOIN hanya bisa diubah nilainya, bukan ditambah atau dihapus barisnya.",
            "JOIN results only allow updating values, not adding or deleting rows."
        ));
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
    use super::{apply, parse_rows_matched, row_sources, Change, GridSpec};
    use crate::driver::Engine::{self, MariaDb, Postgres, Sqlite};

    #[test]
    fn row_source_only_one_table_row() {
        // Tabel `t` boleh diedit dari hasil query ini?
        let can = |sql: &str, e: Engine| row_sources(sql, e).and_then(|r| r.check_table("t", e)).is_ok();
        let ok = |sql: &str, e: Engine| assert!(can(sql, e), "{e:?} harus bisa diedit: {sql}");
        let no = |sql: &str, e: Engine| assert!(!can(sql, e), "{e:?} harus hanya-baca: {sql}");
        for e in [MariaDb, Postgres, Sqlite] {
            ok("SELECT id, nama FROM t", e);
            ok("SELECT id, nama FROM t WHERE a IN (1, 2) ORDER BY a, b LIMIT 5", e);
            ok("SELECT id, 'a, b FROM x, (' AS s FROM t /* , u ( */ WHERE a = 1 -- , (", e);
            ok("SELECT id, nama FROM (SELECT id, nama FROM t WHERE a > 1 ORDER BY a, b) x", e);
            ok("SELECT id FROM t WHERE id IN (SELECT b.id FROM t b, t c)", e);
            ok("SELECT id, EXTRACT(YEAR FROM tgl), nama FROM t", e);
            ok("SELECT a.*, k.* FROM db.t a LEFT JOIN kota k ON (k.id = a.kota_id) WHERE k.id IN (SELECT id FROM t)", e);
            ok("SELECT a.id, k.nama FROM t a, kota k", e);
            ok("SELECT * FROM (t a JOIN u b ON a.id = b.id) JOIN (SELECT id FROM w) c USING (id)", e);
            no("SELECT x.id FROM t x JOIN (SELECT id, nama FROM t) y ON x.id = y.id", e);
            no("SELECT x.id, x.nama FROM (SELECT a.id, b.nama FROM t a, t b) x", e);
            no("SELECT * FROM (SELECT a.id, (SELECT b.nama FROM t b LIMIT 1) AS nama FROM t a) x", e);
            no("SELECT * FROM (WITH c AS (SELECT * FROM t) SELECT * FROM c) x", e);
            no("SELECT id FROM (SELECT id FROM t", e);
            no("SELECT * FROM { OJ t LEFT JOIN u ON 1 = 1 }", e);
        }
        for e in [Postgres, Sqlite] {
            no("SELECT a.id, b.nama FROM t a, t b", e);
            no("SELECT a.id, b.nama FROM t a /* x */ JOIN s.T b ON a.id = b.id", e);
            no("SELECT a.id, b.nama FROM (t a CROSS JOIN \"t\" b)", e);
        }
        // MariaDB/MySQL: self-join di FROM terluar dibedakan lewat alias di metadata.
        ok("SELECT a.id, b.nama FROM t a JOIN t b ON a.id = b.id", MariaDb);
        ok("SELECT id FROM t USE INDEX FOR JOIN (a, b) USE INDEX FOR ORDER BY (a, b) LIMIT 5, 10", MariaDb);
        ok("SELECT id, 'it\\'s (' FROM t", MariaDb);
        no("SELECT id FROM t /*! , t b */", MariaDb);
        ok("SELECT id, E'it\\'s (' , $q$ FROM (, $q$ FROM t LIMIT 1", Postgres);
        ok("SELECT id, (SELECT b.nama FROM t b LIMIT 1) FROM t", Postgres);
        no("SELECT id, (SELECT b.nama FROM t b LIMIT 1) AS nama FROM t", Sqlite);
        let names = |sql: &str, e| row_sources(sql, e).unwrap().names.into_iter().map(|n| n.name).collect::<Vec<_>>();
        assert_eq!(names("SELECT * FROM [tabel saya], main.\"b\"\"c\" x, json_each(y)", Sqlite), ["tabel saya", "b\"c"]);
        assert_eq!(names("SELECT a.* FROM db . `t` AS a STRAIGHT_JOIN u", MariaDb), ["t", "u"]);
    }

    #[test]
    fn update_only_menolak_tambah_dan_hapus() {
        for op in ["insert", "delete"] {
            let ch = Change { op: op.into(), key: vec![], set: vec![], orig: vec![] };
            let e = apply(&GridSpec { update_only: true, changes: vec![ch], confirmed: true, ..Default::default() }).unwrap_err();
            assert!(e.contains("JOIN"), "{e}");
        }
    }

    #[test]
    fn rows_matched_from_server_info() {
        assert_eq!(parse_rows_matched("Rows matched: 1  Changed: 0  Warnings: 0"), Some(1));
        assert_eq!(parse_rows_matched("Rows matched: 12  Changed: 3  Warnings: 1"), Some(12));
        assert_eq!(parse_rows_matched(""), None);
        assert_eq!(parse_rows_matched("Records: 1  Duplicates: 0  Warnings: 0"), None);
    }
}
