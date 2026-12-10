//! DB Designer untuk PostgreSQL: baca struktur tabel (`pg_catalog`), susun rencana SQL (CREATE / ALTER),
//! dan terapkan dalam SATU transaksi (DDL PostgreSQL transaksional: gagal di tengah = tidak ada yang berubah).
//! Model data memakai struct yang sama dengan jalur MariaDB/MySQL (`designer::TableDesign`).
//!
//! Index: Designer menampilkan dan mengedit semua index biasa (btree, hash, GIN, GiST, SP-GiST, BRIN, berekspresi, parsial,
//! `INCLUDE`, `WITH (...)`). Index penopang constraint hanya yang sederhana; constraint EXCLUDE dan index `NULLS NOT DISTINCT`
//! tidak ditampilkan dan tidak pernah disentuh. Jalur Clone/Diff memakai `load_table` (tanpa index khusus; dibawa lewat
//! definisi persis server). Urutan kolom tidak bisa diubah (PostgreSQL tidak mendukung); generated column hanya bisa dihapus.

use crate::designer::{ApplyResult, ColumnDef, FkDef, IndexDef, Plan, TableDesign, Warning};
use crate::driver::{pg, Engine};
use crate::store::ConnConfig;
use postgres::Client;

const PG: Engine = Engine::Postgres;

/// Tipe yang ditawarkan di designer (tipe lain tetap bisa dibaca & dipertahankan bila tidak diubah).
pub const PG_TYPES: &[&str] = &[
    "SMALLINT",
    "INTEGER",
    "BIGINT",
    "NUMERIC",
    "REAL",
    "DOUBLE PRECISION",
    "BOOLEAN",
    "CHARACTER VARYING",
    "CHARACTER",
    "TEXT",
    "BYTEA",
    "DATE",
    "TIME",
    "TIME WITH TIME ZONE",
    "TIMESTAMP",
    "TIMESTAMP WITH TIME ZONE",
    "INTERVAL",
    "UUID",
    "JSON",
    "JSONB",
    "INET",
    "CIDR",
    "MACADDR",
    "XML",
    "MONEY",
];

fn w(level: &str, message: impl Into<String>) -> Warning {
    Warning { level: level.into(), message: message.into() }
}

pub fn check_pg_name(kind: &str, n: &str) -> Result<(), String> {
    if n.trim().is_empty() {
        return Err(format!("Nama {kind} wajib diisi."));
    }
    if n.len() > 63 {
        return Err(format!("Nama {kind} '{n}' lebih dari 63 byte (batas PostgreSQL)."));
    }
    if n.contains('\0') {
        return Err(format!("Nama {kind} '{n}' tidak boleh berisi karakter NUL."));
    }
    Ok(())
}

fn qi(s: &str) -> String {
    PG.quote_ident(s)
}

/// Tabel referensi FK selalu diberi schema: nama polos berarti schema yang sama dengan tabel ini
/// (bukan `search_path`); `schema.tabel` (FK ke schema lain) dipecah agar masing-masing di-quote.
fn render_ref(schema: &str, table: &str) -> String {
    match table.split_once('.') {
        Some((s, t)) if !s.is_empty() && !t.is_empty() => PG.fq(s, t),
        _ => PG.fq(schema, table),
    }
}

// --------------------------------------------------------------------------
// Tipe & default
// --------------------------------------------------------------------------

/// Huruf besar hanya di luar tanda kutip: `"char"` (tipe internal) dan tipe buatan pengguna bertanda kutip peka huruf besar-kecil.
fn upper_outside_quotes(s: &str) -> String {
    let mut in_q = false;
    s.chars()
        .map(|c| {
            if c == '"' {
                in_q = !in_q;
            }
            if in_q || c == '"' {
                c.to_string()
            } else {
                c.to_uppercase().to_string()
            }
        })
        .collect()
}

/// Pecah `format_type()` menjadi (tipe tanpa argumen, argumen). `timestamp(3) with time zone` → ("TIMESTAMP WITH TIME ZONE", "3").
pub fn split_type(formatted: &str) -> (String, String) {
    match (formatted.find('('), formatted.find(')')) {
        (Some(a), Some(b)) if b > a => {
            let length = formatted[a + 1..b].to_string();
            let base = format!("{}{}", &formatted[..a], &formatted[b + 1..]);
            (upper_outside_quotes(base.trim()), length)
        }
        _ => (upper_outside_quotes(formatted.trim()), String::new()),
    }
}

fn valid_type_text(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '[' | ']' | '.' | '"'))
}

/// Gabungkan tipe + argumen: `CHARACTER VARYING`+`255` → `CHARACTER VARYING(255)`, `TIMESTAMP WITH TIME ZONE`+`3` → `TIMESTAMP(3) WITH TIME ZONE`.
pub fn render_type(c: &ColumnDef) -> Result<String, String> {
    let t = upper_outside_quotes(c.data_type.trim());
    if !valid_type_text(&t) {
        return Err(format!("Kolom '{}': tipe '{}' tidak valid.", c.name, c.data_type));
    }
    let len = c.length.trim();
    if len.is_empty() {
        return Ok(t);
    }
    if !len.chars().all(|ch| ch.is_ascii_digit() || ch == ',' || ch == ' ') {
        return Err(format!("Kolom '{}': panjang/presisi '{len}' tidak valid.", c.name));
    }
    let len: String = len.split_whitespace().collect();
    if let Some(stripped) = t.strip_suffix("[]") {
        return Ok(format!("{stripped}({len})[]"));
    }
    if t.starts_with("TIMESTAMP") || t.starts_with("TIME ") || t == "TIME" || t.starts_with("INTERVAL") {
        return Ok(match t.split_once(' ') {
            Some((head, rest)) => format!("{head}({len}) {rest}"),
            None => format!("{t}({len})"),
        });
    }
    Ok(format!("{t}({len})"))
}

fn unquote_literal(s: &str) -> Option<String> {
    // 'abc'::character varying  /  'it''s'::text  /  'abc'
    let rest = s.strip_prefix('\'')?;
    let mut out = String::new();
    let mut chars = rest.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\'' {
            if chars.peek() == Some(&'\'') {
                out.push('\'');
                chars.next();
            } else {
                let tail: String = chars.collect();
                return (tail.is_empty() || tail.starts_with("::")).then_some(out);
            }
        } else {
            out.push(ch);
        }
    }
    None
}

/// `pg_get_expr` default → (default_kind, default_value).
pub fn parse_pg_default(raw: Option<String>, nullable: bool) -> (String, String) {
    match raw {
        None => (if nullable { "null" } else { "none" }.into(), String::new()),
        Some(s) => {
            let t = s.trim().to_string();
            if t.eq_ignore_ascii_case("NULL") || t.to_uppercase().starts_with("NULL::") {
                ("null".into(), String::new())
            } else if let Some(v) = unquote_literal(&t) {
                ("value".into(), v)
            } else if t.parse::<f64>().is_ok() {
                ("value".into(), t)
            } else {
                ("expr".into(), t)
            }
        }
    }
}

fn render_default(c: &ColumnDef) -> Result<Option<String>, String> {
    Ok(match c.default_kind.as_str() {
        "" | "none" => None,
        "null" => Some("NULL".into()),
        "value" => Some(PG.quote_lit(&c.default_value)),
        "expr" => {
            let e = c.default_value.trim();
            if e.is_empty() || e.contains(';') || e.contains("--") || e.contains("/*") {
                return Err(format!("Kolom '{}': ekspresi DEFAULT tidak valid.", c.name));
            }
            Some(e.to_string())
        }
        other => return Err(format!("Jenis default '{other}' tidak dikenal.")),
    })
}

fn render_collate(c: &ColumnDef) -> Result<String, String> {
    if c.collation.is_empty() {
        return Ok(String::new());
    }
    check_pg_name("collation", &c.collation)?;
    Ok(format!(" COLLATE {}", qi(&c.collation)))
}

/// Definisi kolom untuk CREATE TABLE / ADD COLUMN.
pub fn render_column(c: &ColumnDef) -> Result<String, String> {
    render_column_opts(c, false)
}

/// `allow_generated`: dipakai Clone untuk menyalin kolom generated apa adanya (designer UI tetap menolaknya).
pub(crate) fn render_column_opts(c: &ColumnDef, allow_generated: bool) -> Result<String, String> {
    check_pg_name("kolom", &c.name)?;
    if !c.generated.is_empty() {
        if !allow_generated {
            return Err(format!("Kolom generated '{}' tidak bisa dibuat dari designer.", c.name));
        }
        let mut s = format!("{} {} {}", qi(&c.name), render_type(c)?, c.generated);
        if !c.nullable {
            s.push_str(" NOT NULL");
        }
        return Ok(s);
    }
    let mut s = format!("{} {}{}", qi(&c.name), render_type(c)?, render_collate(c)?);
    if c.auto_increment {
        s.push_str(" GENERATED BY DEFAULT AS IDENTITY NOT NULL");
        return Ok(s);
    }
    if let Some(d) = render_default(c)? {
        if d == "NULL" && !c.nullable {
            return Err(format!("Kolom '{}': DEFAULT NULL butuh kolom yang boleh NULL.", c.name));
        }
        if d != "NULL" {
            s.push_str(&format!(" DEFAULT {d}"));
        }
    }
    if !c.nullable {
        s.push_str(" NOT NULL");
    }
    Ok(s)
}

// --------------------------------------------------------------------------
// Index & FK
// --------------------------------------------------------------------------

fn pk_name(table: &str, i: &IndexDef) -> String {
    if i.name.is_empty() || i.name.eq_ignore_ascii_case("PRIMARY") {
        format!("{table}_pkey")
    } else {
        i.name.clone()
    }
}

fn key_cols(cols: &[String]) -> Result<String, String> {
    if cols.is_empty() {
        return Err("Index/key belum punya kolom.".into());
    }
    for c in cols {
        if c.contains('(') {
            return Err(format!("Kolom '{c}': panjang prefix tidak didukung di PostgreSQL."));
        }
    }
    Ok(cols.iter().map(|c| qi(c)).collect::<Vec<_>>().join(", "))
}

/// Teks mentah (ekspresi, kondisi, opsi) tidak boleh menyelipkan perintah lain atau komentar.
fn check_raw(what: &str, s: &str) -> Result<(), String> {
    if s.contains(';') || s.contains("--") || s.contains("/*") || s.contains("*/") || s.contains('\0') {
        return Err(format!("{what} tidak boleh memuat ';' atau komentar SQL."));
    }
    let (mut depth, mut q1, mut q2) = (0i32, false, false);
    for ch in s.chars() {
        match ch {
            '\'' if !q2 => q1 = !q1,
            '"' if !q1 => q2 = !q2,
            '(' if !q1 && !q2 => depth += 1,
            ')' if !q1 && !q2 => {
                depth -= 1;
                if depth < 0 {
                    return Err(format!("{what}: tanda kurung tidak seimbang."));
                }
            }
            _ => {}
        }
    }
    if depth != 0 || q1 || q2 {
        return Err(format!("{what}: tanda kurung atau kutip tidak seimbang."));
    }
    Ok(())
}

fn index_method(i: &IndexDef) -> &str {
    if i.method.trim().is_empty() {
        "btree"
    } else {
        i.method.trim()
    }
}

fn validate_index_extras(i: &IndexDef) -> Result<(), String> {
    let m = index_method(i).to_lowercase();
    if !m.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        || !m.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(format!("Index '{}': metode '{}' tidak valid.", i.name, i.method));
    }
    let plain = m == "btree" && i.include.is_empty() && i.predicate.trim().is_empty() && i.options.trim().is_empty();
    if i.kind == "PRIMARY" && !plain {
        return Err("PRIMARY KEY hanya bisa berupa btree biasa (tanpa INCLUDE, WHERE, atau opsi).".into());
    }
    if i.kind == "UNIQUE" && m != "btree" {
        return Err(format!("Index UNIQUE '{}' hanya bisa memakai metode btree.", i.name));
    }
    if i.constraint && !plain {
        return Err(format!("Index '{}' menopang constraint dan hanya bisa berupa btree biasa.", i.name));
    }
    check_raw(&format!("Index '{}': kondisi WHERE", i.name), &i.predicate)?;
    check_raw(&format!("Index '{}': opsi WITH", i.name), &i.options)?;
    Ok(())
}

/// Pisahkan token pertama (nama kolom, boleh berkutip) dari sisanya (opclass, ASC/DESC, NULLS …).
fn split_first_token(item: &str) -> (String, &str) {
    let t = item.trim();
    if let Some(rest) = t.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].replace("\"\"", "\""), rest[end + 1..].trim_start());
        }
    }
    match t.find(char::is_whitespace) {
        Some(p) => (t[..p].to_string(), t[p..].trim_start()),
        None => (t.to_string(), ""),
    }
}

/// Satu item kunci index: nama kolom polos (+ opclass/ASC/DESC/NULLS) atau ekspresi mentah (`lower(nama)`, `(a + b)`).
fn render_key_item(item: &str, has_col: &dyn Fn(&str) -> bool, idx: &str) -> Result<String, String> {
    let t = item.trim();
    if t.is_empty() {
        return Err(format!("Index '{idx}': ada kunci kosong."));
    }
    check_raw(&format!("Index '{idx}': kunci '{t}'"), t)?;
    if let Some(open) = t.find('(') {
        let inner = &t[open + 1..];
        if t.ends_with(')') && inner.len() > 1 && inner[..inner.len() - 1].chars().all(|c| c.is_ascii_digit()) && has_col(&t[..open]) {
            return Err(format!("Kolom '{t}': panjang prefix tidak didukung di PostgreSQL."));
        }
    }
    if has_col(t) {
        return Ok(qi(t));
    }
    let (first, rest) = split_first_token(t);
    if !t.starts_with('(') && has_col(&first) {
        return Ok(if rest.is_empty() { qi(&first) } else { format!("{} {rest}", qi(&first)) });
    }
    if t.contains('(') {
        return Ok(t.to_string());
    }
    Err(format!("Index '{idx}' memakai kolom '{first}' yang tidak ada."))
}

fn render_keys(cols: &[String], has_col: &dyn Fn(&str) -> bool, idx: &str) -> Result<String, String> {
    if cols.is_empty() {
        return Err(format!("Index '{idx}' belum punya kolom."));
    }
    Ok(cols.iter().map(|c| render_key_item(c, has_col, idx)).collect::<Result<Vec<_>, _>>()?.join(", "))
}

/// `CREATE [UNIQUE] INDEX [CONCURRENTLY] nama ON tabel [USING metode] (kunci) [INCLUDE (…)] [WITH (…)] [WHERE …]`.
fn index_stmt(table: &str, i: &IndexDef, d: &TableDesign) -> Result<String, String> {
    index_stmt_opts(table, i, d, false)
}

fn index_stmt_opts(table: &str, i: &IndexDef, d: &TableDesign, concurrently: bool) -> Result<String, String> {
    let has_col = |n: &str| d.columns.iter().any(|c| c.name == n);
    let keys = render_keys(&i.columns, &has_col, &i.name)?;
    let conc = if concurrently && i.kind != "PRIMARY" && !i.constraint { "CONCURRENTLY " } else { "" };
    let mut s = format!("CREATE {}INDEX {conc}{} ON {table}", if i.kind == "UNIQUE" { "UNIQUE " } else { "" }, qi(&i.name));
    let m = index_method(i).to_lowercase();
    if m != "btree" {
        s.push_str(&format!(" USING {m}"));
    }
    s.push_str(&format!(" ({keys})"));
    if !i.include.is_empty() {
        s.push_str(&format!(" INCLUDE ({})", i.include.iter().map(|c| qi(c)).collect::<Vec<_>>().join(", ")));
    }
    if !i.options.trim().is_empty() {
        s.push_str(&format!(" WITH ({})", i.options.trim()));
    }
    if !i.predicate.trim().is_empty() {
        s.push_str(&format!(" WHERE {}", i.predicate.trim()));
    }
    Ok(s)
}

const FK_RULES: &[&str] = &["RESTRICT", "CASCADE", "SET NULL", "NO ACTION", "SET DEFAULT"];

fn render_fk(schema: &str, f: &FkDef) -> Result<String, String> {
    check_pg_name("foreign key", &f.name)?;
    if f.columns.is_empty() || f.columns.len() != f.ref_columns.len() {
        return Err(format!("Foreign key '{}': jumlah kolom dan kolom referensi harus sama dan tidak kosong.", f.name));
    }
    if f.ref_table.trim().is_empty() {
        return Err(format!("Foreign key '{}': pilih tabel referensi.", f.name));
    }
    let mut s = format!(
        "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({})",
        qi(&f.name),
        key_cols(&f.columns)?,
        render_ref(schema, &f.ref_table),
        key_cols(&f.ref_columns)?
    );
    for (kw, rule) in [("ON DELETE", &f.on_delete), ("ON UPDATE", &f.on_update)] {
        let r = rule.trim().to_uppercase();
        if r.is_empty() || r == "NO ACTION" {
            continue;
        }
        if !FK_RULES.contains(&r.as_str()) {
            return Err(format!("Foreign key '{}': aturan {kw} '{r}' tidak dikenal.", f.name));
        }
        s.push_str(&format!(" {kw} {r}"));
    }
    Ok(s)
}

// --------------------------------------------------------------------------
// Validasi
// --------------------------------------------------------------------------

fn validate(d: &TableDesign) -> Result<Vec<Warning>, String> {
    check_pg_name("tabel", &d.name)?;
    if d.columns.is_empty() {
        return Err("Tabel butuh minimal 1 kolom.".into());
    }
    let mut warnings = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for c in &d.columns {
        check_pg_name("kolom", &c.name)?;
        if !seen.insert(c.name.clone()) {
            return Err(format!("Nama kolom '{}' dipakai lebih dari sekali.", c.name));
        }
    }
    let has_col = |n: &str| d.columns.iter().any(|c| c.name == n);
    let mut names = std::collections::HashSet::new();
    let mut primaries = 0;
    for i in &d.indexes {
        if i.kind == "PRIMARY" {
            primaries += 1;
        } else {
            check_pg_name("index", &i.name)?;
            if !names.insert(i.name.clone()) {
                return Err(format!("Nama index '{}' dipakai lebih dari sekali.", i.name));
            }
        }
        if !matches!(i.kind.as_str(), "PRIMARY" | "UNIQUE" | "INDEX") {
            return Err(format!("Jenis index '{}' tidak didukung di PostgreSQL (hanya PRIMARY, UNIQUE, INDEX).", i.kind));
        }
        validate_index_extras(i)?;
        render_keys(&i.columns, &has_col, &i.name)?;
        for c in &i.include {
            if !has_col(c) {
                return Err(format!("Index '{}': kolom INCLUDE '{c}' tidak ada.", i.name));
            }
        }
    }
    if primaries > 1 {
        return Err("Hanya boleh ada satu PRIMARY KEY.".into());
    }
    for f in &d.fks {
        for c in &f.columns {
            if !has_col(c) {
                return Err(format!("Foreign key '{}' memakai kolom '{c}' yang tidak ada.", f.name));
            }
        }
    }
    if primaries == 0 {
        warnings.push(w("warn", "Tabel tidak punya PRIMARY KEY. Disarankan selalu ada (replikasi, ORM, verifikasi transfer)."));
    }
    Ok(warnings)
}

fn comment_stmt(target: &str, text: &str) -> String {
    if text.is_empty() {
        format!("COMMENT ON {target} IS NULL")
    } else {
        format!("COMMENT ON {target} IS {}", PG.quote_lit(text))
    }
}

// --------------------------------------------------------------------------
// Rencana SQL
// --------------------------------------------------------------------------

pub fn plan_create(schema: &str, d: &TableDesign) -> Result<Plan, String> {
    plan_create_opts(schema, d, false)
}

pub(crate) fn plan_create_opts(schema: &str, d: &TableDesign, allow_generated: bool) -> Result<Plan, String> {
    let mut warnings = validate(d)?;
    let table = PG.fq(schema, &d.name);
    let mut parts: Vec<String> = Vec::new();
    for c in &d.columns {
        parts.push(format!("  {}", render_column_opts(c, allow_generated)?));
    }
    let mut after: Vec<String> = Vec::new();
    for i in &d.indexes {
        if i.kind == "PRIMARY" {
            parts.push(format!("  CONSTRAINT {} PRIMARY KEY ({})", qi(&pk_name(&d.name, i)), key_cols(&i.columns)?));
        } else {
            after.push(index_stmt(&table, i, d)?);
        }
    }
    for f in &d.fks {
        parts.push(format!("  {}", render_fk(schema, f)?));
    }
    let mut statements = vec![format!("CREATE TABLE {table} (\n{}\n)", parts.join(",\n"))];
    statements.extend(after);
    if !d.comment.is_empty() {
        statements.push(comment_stmt(&format!("TABLE {table}"), &d.comment));
    }
    for c in d.columns.iter().filter(|c| !c.comment.is_empty()) {
        statements.push(comment_stmt(&format!("COLUMN {table}.{}", qi(&c.name)), &c.comment));
    }
    warnings.push(w("info", format!("Tabel baru {} akan dibuat.", d.name)));
    Ok(Plan { statements, warnings, needs_confirm: false })
}

fn same_fk(schema: &str, a: &FkDef, b: &FkDef) -> bool {
    render_fk(schema, a).ok() == render_fk(schema, b).ok()
}

pub fn plan_alter(schema: &str, old: &TableDesign, d: &TableDesign) -> Result<Plan, String> {
    let mut warnings = validate(d)?;
    let mut st: Vec<String> = Vec::new();
    let mut danger = false;
    let mut table_name = old.name.clone();
    let mut target = PG.fq(schema, &table_name);

    // Nama kolom lama → baru (untuk membandingkan index/FK yang otomatis ikut berganti nama di PostgreSQL).
    let renamed = |old_col: &str| -> String {
        d.columns.iter().find(|c| c.original.as_deref() == Some(old_col)).map(|c| c.name.clone()).unwrap_or_else(|| old_col.to_string())
    };
    let same_idx = |oi: &IndexDef, ni: &IndexDef| {
        ni.kind == oi.kind
            && ni.name == oi.name
            && ni.columns == oi.columns.iter().map(|c| renamed(c)).collect::<Vec<_>>()
            && index_method(ni).eq_ignore_ascii_case(index_method(oi))
            && ni.include == oi.include.iter().map(|c| renamed(c)).collect::<Vec<_>>()
            && ni.predicate.trim() == oi.predicate.trim()
            && ni.options.trim() == oi.options.trim()
    };
    let same_fk_renamed = |of: &FkDef, nf: &FkDef| {
        let mut o = of.clone();
        o.columns = of.columns.iter().map(|c| renamed(c)).collect();
        same_fk(schema, &o, nf)
    };

    // ---- 1. Foreign key & index yang dihapus/berubah dilepas lebih dulu.
    for of in &old.fks {
        match d.fks.iter().find(|f| f.original.as_deref() == Some(&of.name)) {
            Some(nf) if same_fk_renamed(of, nf) => {}
            found => {
                st.push(format!("ALTER TABLE {target} DROP CONSTRAINT {}", qi(&of.name)));
                if found.is_none() {
                    warnings.push(w("warn", format!("Foreign key {} dihapus.", of.name)));
                }
            }
        }
    }
    let mut used_concurrently = false;
    let mut skipped_conc_for_constraint = false;
    for oi in &old.indexes {
        let ni = d.indexes.iter().find(|i| i.original.as_deref() == Some(&oi.name));
        if ni.map(|ni| same_idx(oi, ni)).unwrap_or(false) {
            continue;
        }
        if oi.kind == "PRIMARY" || oi.constraint {
            if d.index_concurrently {
                skipped_conc_for_constraint = true;
            }
            st.push(format!("ALTER TABLE {target} DROP CONSTRAINT {}", qi(&oi.name)));
        } else {
            let conc = if d.index_concurrently {
                used_concurrently = true;
                "CONCURRENTLY "
            } else {
                ""
            };
            st.push(format!("DROP INDEX {conc}{}", PG.fq(schema, &oi.name)));
        }
        if oi.kind == "PRIMARY" {
            warnings.push(w("danger", "PRIMARY KEY diubah/dihapus."));
            danger = true;
        } else if ni.is_none() {
            warnings.push(w("warn", format!("Index {} dihapus — query yang memakainya bisa melambat.", oi.name)));
        }
    }

    // ---- 2. Kolom dihapus
    for oc in &old.columns {
        if !d.columns.iter().any(|c| c.original.as_deref() == Some(&oc.name)) {
            st.push(format!("ALTER TABLE {target} DROP COLUMN {}", qi(&oc.name)));
            warnings.push(w("danger", format!("Kolom {} beserta SELURUH datanya akan dihapus permanen.", oc.name)));
            danger = true;
        }
    }

    // ---- 3. Ganti nama tabel
    if d.name != old.name {
        st.push(format!("ALTER TABLE {target} RENAME TO {}", qi(&d.name)));
        warnings.push(w(
            "warn",
            format!("Tabel {} diganti nama menjadi {}. Query/aplikasi yang memakai nama lama akan gagal.", old.name, d.name),
        ));
        table_name = d.name.clone();
        target = PG.fq(schema, &table_name);
    }

    // ---- 4. Kolom: ganti nama / ubah / tambah
    let kept_old: Vec<&str> =
        old.columns.iter().map(|c| c.name.as_str()).filter(|n| d.columns.iter().any(|c| c.original.as_deref() == Some(n))).collect();
    let kept_new: Vec<&str> = d.columns.iter().filter_map(|c| c.original.as_deref()).collect();
    if kept_old != kept_new {
        warnings.push(w("info", "PostgreSQL tidak mendukung memindah urutan kolom; urutan di server tidak berubah."));
    }
    let mut col_comments: Vec<String> = Vec::new();
    for c in &d.columns {
        let col = qi(&c.name);
        match &c.original {
            None => {
                st.push(format!("ALTER TABLE {target} ADD COLUMN {}", render_column(c)?));
                if !c.nullable && !c.auto_increment && c.default_kind != "value" && c.default_kind != "expr" {
                    warnings.push(w("warn", format!("Kolom baru {} NOT NULL tanpa default: gagal bila tabel sudah berisi baris.", c.name)));
                }
                if !c.comment.is_empty() {
                    col_comments.push(comment_stmt(&format!("COLUMN {target}.{col}"), &c.comment));
                }
            }
            Some(orig) => {
                let oc = old
                    .columns
                    .iter()
                    .find(|x| &x.name == orig)
                    .ok_or_else(|| format!("Kolom asal '{orig}' tidak ditemukan di server — muat ulang tabel."))?;
                if !c.generated.is_empty() {
                    let mut probe = oc.clone();
                    probe.original = c.original.clone();
                    if *c != probe {
                        return Err(format!("Kolom generated '{}' tidak bisa diubah dari designer.", c.name));
                    }
                    continue;
                }
                if c.name != oc.name {
                    st.push(format!("ALTER TABLE {target} RENAME COLUMN {} TO {col}", qi(&oc.name)));
                    warnings.push(w("warn", format!("Kolom {} diganti nama menjadi {}.", oc.name, c.name)));
                }
                let type_changed = render_type(c)? != render_type(oc)? || c.collation != oc.collation;
                if oc.auto_increment && !c.auto_increment {
                    st.push(format!("ALTER TABLE {target} ALTER COLUMN {col} DROP IDENTITY"));
                }
                if type_changed {
                    let t = render_type(c)?;
                    st.push(format!("ALTER TABLE {target} ALTER COLUMN {col} TYPE {t}{} USING {col}::{t}", render_collate(c)?));
                    warnings.push(w(
                        "danger",
                        format!(
                            "Tipe kolom {} berubah: {} → {}. Data dikonversi; gagal (dan semua perubahan dibatalkan) bila ada nilai yang tidak bisa dikonversi.",
                            c.name,
                            render_type(oc)?,
                            t
                        ),
                    ));
                    danger = true;
                }
                if c.auto_increment {
                    if !oc.auto_increment {
                        if render_default(oc)?.is_some_and(|d| d != "NULL") {
                            st.push(format!("ALTER TABLE {target} ALTER COLUMN {col} DROP DEFAULT"));
                        }
                        st.push(format!("ALTER TABLE {target} ALTER COLUMN {col} SET NOT NULL"));
                        st.push(format!("ALTER TABLE {target} ALTER COLUMN {col} ADD GENERATED BY DEFAULT AS IDENTITY"));
                    }
                } else {
                    let (od, nd) = (render_default(oc)?.filter(|d| d != "NULL"), render_default(c)?.filter(|d| d != "NULL"));
                    if od != nd {
                        st.push(match nd {
                            Some(v) => format!("ALTER TABLE {target} ALTER COLUMN {col} SET DEFAULT {v}"),
                            None => format!("ALTER TABLE {target} ALTER COLUMN {col} DROP DEFAULT"),
                        });
                    }
                    if oc.nullable != c.nullable {
                        st.push(format!("ALTER TABLE {target} ALTER COLUMN {col} {} NOT NULL", if c.nullable { "DROP" } else { "SET" }));
                        if !c.nullable {
                            warnings.push(w("warn", format!("Kolom {} menjadi NOT NULL: gagal bila masih ada baris NULL.", c.name)));
                        }
                    }
                }
                if c.comment != oc.comment {
                    col_comments.push(comment_stmt(&format!("COLUMN {target}.{col}"), &c.comment));
                }
            }
        }
    }

    // ---- 5. Index & FK baru/berubah
    for ni in &d.indexes {
        let unchanged =
            ni.original.as_ref().and_then(|o| old.indexes.iter().find(|i| &i.name == o)).map(|oi| same_idx(oi, ni)).unwrap_or(false);
        if unchanged {
            continue;
        }
        if ni.kind == "PRIMARY" {
            if d.index_concurrently {
                skipped_conc_for_constraint = true;
            }
            st.push(format!(
                "ALTER TABLE {target} ADD CONSTRAINT {} PRIMARY KEY ({})",
                qi(&pk_name(&table_name, ni)),
                key_cols(&ni.columns)?
            ));
        } else {
            if d.index_concurrently {
                if ni.constraint {
                    skipped_conc_for_constraint = true;
                } else {
                    used_concurrently = true;
                }
            }
            st.push(index_stmt_opts(&target, ni, d, d.index_concurrently)?);
        }
        if ni.kind != "INDEX" {
            warnings.push(w("info", format!("{} {} akan gagal bila sudah ada data duplikat — data tidak akan diubah.", ni.kind, ni.name)));
        }
    }
    for nf in &d.fks {
        let unchanged =
            nf.original.as_ref().and_then(|o| old.fks.iter().find(|f| &f.name == o)).map(|of| same_fk_renamed(of, nf)).unwrap_or(false);
        if !unchanged {
            st.push(format!("ALTER TABLE {target} ADD {}", render_fk(schema, nf)?));
            warnings.push(w("info", "Foreign key baru divalidasi terhadap seluruh data; gagal bila ada baris yatim."));
        }
    }

    // ---- 6. Komentar
    if d.comment != old.comment {
        st.push(comment_stmt(&format!("TABLE {target}"), &d.comment));
    }
    st.extend(col_comments);

    if used_concurrently {
        warnings.push(w(
            "warn",
            "Mode CONCURRENTLY menjalankan CREATE/DROP INDEX di luar transaksi agar tidak mengunci penulisan tabel besar. Langkah ini tidak otomatis di-ROLLBACK bila langkah lain gagal, dan CREATE INDEX CONCURRENTLY yang gagal dapat meninggalkan index berstatus INVALID.",
        ));
    }
    if skipped_conc_for_constraint {
        warnings.push(w(
            "info",
            "PRIMARY KEY / index bertopang constraint tetap dijalankan di dalam transaksi (PostgreSQL tidak mendukung CONCURRENTLY untuk constraint).",
        ));
    }
    if st.is_empty() {
        warnings.push(w("info", "Tidak ada perubahan."));
    }
    Ok(Plan { statements: st, warnings, needs_confirm: danger })
}

// --------------------------------------------------------------------------
// Membaca struktur dari server
// --------------------------------------------------------------------------

/// Untuk Clone/Diff: index khusus (non-btree, ekspresi, parsial, INCLUDE) tidak dimuat karena dibawa lewat definisi persis server.
pub fn load_table(client: &mut Client, schema: &str, table: &str) -> Result<TableDesign, String> {
    load_table_opts(client, schema, table, false)
}

/// Untuk Designer: semua index biasa dimuat (lihat catatan di kepala berkas).
pub fn load_table_full(client: &mut Client, schema: &str, table: &str) -> Result<TableDesign, String> {
    load_table_opts(client, schema, table, true)
}

/// Hasil urai `pg_get_indexdef`.
#[derive(Debug, PartialEq)]
pub(crate) struct ParsedIndex {
    pub method: String,
    pub keys: Vec<String>,
    pub include: Vec<String>,
    pub options: String,
    pub predicate: String,
}

/// Bagi teks pada koma tingkat teratas (di luar kurung dan kutip).
fn split_top(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut depth, mut q1, mut q2) = (Vec::new(), String::new(), 0i32, false, false);
    for ch in s.chars() {
        match ch {
            '\'' if !q2 => q1 = !q1,
            '"' if !q1 => q2 = !q2,
            '(' if !q1 && !q2 => depth += 1,
            ')' if !q1 && !q2 => depth -= 1,
            ',' if depth == 0 && !q1 && !q2 => {
                out.push(cur.trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// Ambil isi kurung seimbang yang dimulai tepat di awal `s` (setelah spasi); kembalikan (isi, sisa).
fn take_parens(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if !s.starts_with('(') {
        return None;
    }
    let (mut depth, mut q1, mut q2) = (0i32, false, false);
    for (i, ch) in s.char_indices() {
        match ch {
            '\'' if !q2 => q1 = !q1,
            '"' if !q1 => q2 = !q2,
            '(' if !q1 && !q2 => depth += 1,
            ')' if !q1 && !q2 => {
                depth -= 1;
                if depth == 0 {
                    return Some((&s[1..i], &s[i + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// `CREATE [UNIQUE] INDEX n ON t USING m (keys) [INCLUDE (..)] [NULLS NOT DISTINCT] [WITH (..)] [TABLESPACE x] [WHERE ..]`.
/// None bila bentuknya tidak dikenali atau memakai fitur yang belum didukung (NULLS NOT DISTINCT).
pub(crate) fn parse_indexdef(def: &str) -> Option<ParsedIndex> {
    let pos = def.find(" USING ")?;
    let after = &def[pos + 7..];
    let (method, rest) = after.split_once(' ')?;
    let (keys, mut rest) = take_parens(rest)?;
    let mut p = ParsedIndex {
        method: method.to_string(),
        keys: split_top(keys),
        include: Vec::new(),
        options: String::new(),
        predicate: String::new(),
    };
    loop {
        let r = rest.trim_start();
        if r.is_empty() {
            break;
        }
        if let Some(x) = r.strip_prefix("INCLUDE ") {
            let (inner, tail) = take_parens(x)?;
            p.include = split_top(inner).into_iter().map(|c| c.trim_matches('"').to_string()).collect();
            rest = tail;
        } else if let Some(x) = r.strip_prefix("WITH ") {
            let (inner, tail) = take_parens(x)?;
            p.options = inner.trim().to_string();
            rest = tail;
        } else if let Some(x) = r.strip_prefix("TABLESPACE ") {
            rest = x.split_once(' ').map(|(_, t)| t).unwrap_or("");
        } else {
            p.predicate = r.strip_prefix("WHERE ")?.trim().to_string();
            rest = "";
        }
    }
    if p.keys.is_empty() {
        return None;
    }
    Some(p)
}

fn load_table_opts(client: &mut Client, schema: &str, table: &str, special: bool) -> Result<TableDesign, String> {
    let trow = client
        .query_opt(
            "SELECT COALESCE(obj_description(c.oid, 'pg_class'), '') FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p')",
            &[&schema, &table],
        )
        .map_err(pg::pg_err)?
        .ok_or_else(|| format!("Tabel {schema}.{table} tidak ditemukan."))?;
    let comment: String = trow.get(0);

    let rows = client
        .query(
            "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, pg_get_expr(d.adbin, d.adrelid), \
             a.attidentity::text, a.attgenerated::text, \
             COALESCE(CASE WHEN a.attcollation <> 0 AND a.attcollation <> t.typcollation THEN coll.collname::text END, ''), \
             COALESCE(col_description(c.oid, a.attnum), '') \
             FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_type t ON t.oid = a.atttypid \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             LEFT JOIN pg_collation coll ON coll.oid = a.attcollation \
             WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            &[&schema, &table],
        )
        .map_err(pg::pg_err)?;
    let mut columns = Vec::new();
    for r in &rows {
        let name: String = r.get(0);
        let formatted: String = r.get(1);
        let nullable: bool = r.get(2);
        let raw_default: Option<String> = r.get(3);
        let identity: String = r.get(4);
        let generated_kind: String = r.get(5);
        let (data_type, length) = split_type(&formatted);
        let is_generated = generated_kind == "s";
        let is_identity = !identity.is_empty();
        let (default_kind, default_value) =
            if is_identity || is_generated { ("none".to_string(), String::new()) } else { parse_pg_default(raw_default.clone(), nullable) };
        columns.push(ColumnDef {
            original: Some(name.clone()),
            name,
            data_type,
            length,
            nullable,
            default_kind,
            default_value,
            auto_increment: is_identity,
            collation: r.get(6),
            comment: r.get(7),
            generated: if is_generated {
                format!("GENERATED ALWAYS AS ({}) STORED", raw_default.unwrap_or_default())
            } else {
                String::new()
            },
            ..Default::default()
        });
    }

    let col_names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
    let idx_rows = client
        .query(
            "SELECT ic.relname::text, i.indisprimary, i.indisunique, am.amname::text, \
             (i.indpred IS NOT NULL OR i.indexprs IS NOT NULL), \
             EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid AND k.contype IN ('p', 'u', 'x')), \
             ARRAY(SELECT a.attname::text FROM unnest(i.indkey::int2[]) WITH ORDINALITY AS u(attnum, ord) \
                   JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = u.attnum \
                   WHERE u.ord <= i.indnkeyatts ORDER BY u.ord), \
             i.indnkeyatts::int, pg_get_indexdef(i.indexrelid), \
             EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid AND k.contype = 'x'), i.indisvalid \
             FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid JOIN pg_class t ON t.oid = i.indrelid \
             JOIN pg_namespace n ON n.oid = t.relnamespace JOIN pg_am am ON am.oid = ic.relam \
             WHERE n.nspname = $1 AND t.relname = $2 ORDER BY i.indisprimary DESC, ic.relname",
            &[&schema, &table],
        )
        .map_err(pg::pg_err)?;
    let mut indexes = Vec::new();
    for r in &idx_rows {
        let (name, primary, unique, method, complex, is_constraint): (String, bool, bool, String, bool, bool) =
            (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5));
        let cols: Vec<String> = r.get(6);
        let nkey: i32 = r.get(7);
        let (def, is_exclude, valid): (String, bool, bool) = (r.get(8), r.get(9), r.get(10));
        let simple = !(complex || method != "btree" || cols.len() != nkey as usize) && !(special && !is_constraint);
        let (mut cols, mut extra) =
            (cols, ParsedIndex { method: String::new(), keys: vec![], include: vec![], options: String::new(), predicate: String::new() });
        if !simple {
            // Index penopang constraint tetap hanya yang sederhana; EXCLUDE dan index tidak valid tidak disentuh.
            if !special || is_constraint || is_exclude || !valid {
                continue;
            }
            let Some(parsed) = parse_indexdef(&def) else { continue };
            let names: Vec<&str> = col_names.iter().map(String::as_str).collect();
            cols = parsed
                .keys
                .iter()
                .map(|k| {
                    let (first, rest) = split_first_token(k);
                    if rest.is_empty() && names.contains(&first.as_str()) {
                        first
                    } else {
                        k.clone()
                    }
                })
                .collect();
            extra = parsed;
        }
        let kind = if primary {
            "PRIMARY"
        } else if unique {
            "UNIQUE"
        } else {
            "INDEX"
        };
        let method = if extra.method.is_empty() || extra.method == "btree" { String::new() } else { extra.method };
        indexes.push(IndexDef {
            original: Some(name.clone()),
            name,
            kind: kind.into(),
            columns: cols,
            constraint: is_constraint,
            method,
            include: extra.include,
            predicate: extra.predicate,
            options: extra.options,
        });
    }

    let fk_rows = client
        .query(
            "SELECT c.conname::text, \
             ARRAY(SELECT a.attname::text FROM unnest(c.conkey) WITH ORDINALITY AS u(attnum, ord) \
                   JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = u.attnum ORDER BY u.ord), \
             rn.nspname::text, rt.relname::text, \
             ARRAY(SELECT a.attname::text FROM unnest(c.confkey) WITH ORDINALITY AS u(attnum, ord) \
                   JOIN pg_attribute a ON a.attrelid = c.confrelid AND a.attnum = u.attnum ORDER BY u.ord), \
             c.confdeltype::text, c.confupdtype::text \
             FROM pg_constraint c JOIN pg_class t ON t.oid = c.conrelid JOIN pg_namespace n ON n.oid = t.relnamespace \
             JOIN pg_class rt ON rt.oid = c.confrelid JOIN pg_namespace rn ON rn.oid = rt.relnamespace \
             WHERE c.contype = 'f' AND n.nspname = $1 AND t.relname = $2 ORDER BY c.conname",
            &[&schema, &table],
        )
        .map_err(pg::pg_err)?;
    let rule = |c: &str| match c {
        "r" => "RESTRICT",
        "c" => "CASCADE",
        "n" => "SET NULL",
        "d" => "SET DEFAULT",
        _ => "NO ACTION",
    };
    let fks = fk_rows
        .iter()
        .map(|r| {
            let name: String = r.get(0);
            let (ref_schema, ref_tbl): (String, String) = (r.get(2), r.get(3));
            let (del, upd): (String, String) = (r.get(5), r.get(6));
            FkDef {
                original: Some(name.clone()),
                name,
                columns: r.get(1),
                ref_table: if ref_schema == schema { ref_tbl } else { format!("{ref_schema}.{ref_tbl}") },
                ref_columns: r.get(4),
                on_delete: rule(&del).into(),
                on_update: rule(&upd).into(),
            }
        })
        .collect();

    Ok(TableDesign {
        original: Some(table.to_string()),
        name: table.to_string(),
        engine: "PostgreSQL".into(),
        collation: String::new(),
        comment,
        columns,
        indexes,
        fks,
        index_concurrently: false,
    })
}

// --------------------------------------------------------------------------
// Terapkan & operasi skema
// --------------------------------------------------------------------------

pub(crate) fn is_concurrent_index_stmt(sql: &str) -> bool {
    let u = sql.trim_start().to_ascii_uppercase();
    u.starts_with("CREATE INDEX CONCURRENTLY ")
        || u.starts_with("CREATE UNIQUE INDEX CONCURRENTLY ")
        || u.starts_with("DROP INDEX CONCURRENTLY ")
}

/// Jalankan semua statement dalam satu transaksi. Statement `INDEX CONCURRENTLY` dijalankan di luar blok transaksi.
pub fn exec_transaction(c: &ConnConfig, statements: &[String]) -> Result<ApplyResult, String> {
    let mut client = pg::connect(c)?;
    let mut res = ApplyResult { executed: Vec::new(), error: None, failed_statement: None };
    if !statements.iter().any(|s| is_concurrent_index_stmt(s)) {
        client.batch_execute("BEGIN").map_err(pg::pg_err)?;
        // Jangan menggantung selamanya menunggu lock tabel yang sedang dipakai sesi lain.
        let _ = client.batch_execute("SET LOCAL lock_timeout = '15s'");
        for s in statements {
            if let Err(e) = client.batch_execute(s) {
                let _ = client.batch_execute("ROLLBACK");
                res.error = Some(format!("{} — semua perubahan dibatalkan (ROLLBACK).", pg::pg_err(e)));
                res.failed_statement = Some(s.clone());
                return Ok(res);
            }
        }
        client.batch_execute("COMMIT").map_err(pg::pg_err)?;
        res.executed = statements.to_vec();
        return Ok(res);
    }

    let mut i = 0;
    while i < statements.len() {
        if is_concurrent_index_stmt(&statements[i]) {
            let s = &statements[i];
            if let Err(e) = client.batch_execute(s) {
                let is_create = s.trim_start().to_ascii_uppercase().starts_with("CREATE ");
                let hint = if is_create {
                    "\nCatatan: CREATE INDEX CONCURRENTLY yang gagal dapat meninggalkan index berstatus INVALID — hapus index tersebut sebelum mencoba lagi."
                } else {
                    ""
                };
                let prefix = if res.executed.is_empty() {
                    String::new()
                } else {
                    format!(" ({} statement sebelumnya sudah dijalankan)", res.executed.len())
                };
                res.error = Some(format!("{}{prefix}.{hint}", pg::pg_err(e)));
                res.failed_statement = Some(s.clone());
                return Ok(res);
            }
            res.executed.push(s.clone());
            i += 1;
        } else {
            let start = i;
            while i < statements.len() && !is_concurrent_index_stmt(&statements[i]) {
                i += 1;
            }
            let chunk = &statements[start..i];
            client.batch_execute("BEGIN").map_err(pg::pg_err)?;
            let _ = client.batch_execute("SET LOCAL lock_timeout = '15s'");
            for s in chunk {
                if let Err(e) = client.batch_execute(s) {
                    let _ = client.batch_execute("ROLLBACK");
                    let prefix = if res.executed.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "Catatan: {} statement sebelumnya sudah dieksekusi di luar blok transaksi ini dan tidak dibatalkan. ",
                            res.executed.len()
                        )
                    };
                    res.error = Some(format!("{}{} — blok transaksi ini dibatalkan (ROLLBACK).", prefix, pg::pg_err(e)));
                    res.failed_statement = Some(s.clone());
                    return Ok(res);
                }
            }
            client.batch_execute("COMMIT").map_err(pg::pg_err)?;
            res.executed.extend(chunk.iter().cloned());
        }
    }
    Ok(res)
}

pub fn is_system_schema(name: &str) -> bool {
    let n = name.to_lowercase();
    n == "information_schema" || n.starts_with("pg_")
}

pub fn create_schema_sql(name: &str) -> Result<String, String> {
    check_pg_name("schema", name)?;
    if is_system_schema(name) {
        return Err("Nama schema yang diawali 'pg_' atau 'information_schema' dicadangkan PostgreSQL.".into());
    }
    Ok(format!("CREATE SCHEMA {}", qi(name)))
}

/// Tanpa CASCADE: schema yang masih berisi objek ditolak server (lebih aman daripada menghapus diam-diam).
pub fn drop_schema_sql(name: &str) -> Result<String, String> {
    if is_system_schema(name) {
        return Err("Schema sistem tidak boleh dihapus.".into());
    }
    Ok(format!("DROP SCHEMA {}", qi(name)))
}

pub fn drop_table_sql(schema: &str, table: &str) -> String {
    format!("DROP TABLE {}", PG.fq(schema, table))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, t: &str) -> ColumnDef {
        ColumnDef { name: name.into(), data_type: t.into(), nullable: true, default_kind: "none".into(), ..Default::default() }
    }

    fn design() -> TableDesign {
        TableDesign {
            name: "pegawai".into(),
            columns: vec![
                ColumnDef { auto_increment: true, nullable: false, ..col("id", "BIGINT") },
                ColumnDef { nullable: false, length: "100".into(), ..col("nama", "CHARACTER VARYING") },
                ColumnDef { default_kind: "value".into(), default_value: "aktif".into(), ..col("status", "TEXT") },
            ],
            indexes: vec![
                IndexDef { name: "PRIMARY".into(), kind: "PRIMARY".into(), columns: vec!["id".into()], ..Default::default() },
                IndexDef { name: "idx_nama".into(), kind: "INDEX".into(), columns: vec!["nama".into()], ..Default::default() },
            ],
            ..Default::default()
        }
    }

    /// Simulasi hasil load_table: semua kolom/index/FK memiliki `original`.
    fn as_loaded(mut d: TableDesign) -> TableDesign {
        d.original = Some(d.name.clone());
        for c in &mut d.columns {
            c.original = Some(c.name.clone());
        }
        for i in &mut d.indexes {
            i.original = Some(i.name.clone());
            if i.kind == "PRIMARY" {
                i.name = format!("{}_pkey", d.name);
                i.original = Some(i.name.clone());
            }
        }
        d
    }

    #[test]
    fn type_split_and_render_roundtrip() {
        assert_eq!(split_type("character varying(255)"), ("CHARACTER VARYING".into(), "255".into()));
        assert_eq!(split_type("numeric(10,2)"), ("NUMERIC".into(), "10,2".into()));
        assert_eq!(split_type("timestamp(3) with time zone"), ("TIMESTAMP WITH TIME ZONE".into(), "3".into()));
        assert_eq!(split_type("integer"), ("INTEGER".into(), String::new()));
        // Tipe bertanda kutip dipertahankan persis ("char" ≠ CHAR; nama tipe pengguna peka huruf besar-kecil).
        assert_eq!(split_type("\"char\""), ("\"char\"".into(), String::new()));
        assert_eq!(split_type("\"MyEnum\"[]"), ("\"MyEnum\"[]".into(), String::new()));
        assert_eq!(split_type("character varying(10)[]"), ("CHARACTER VARYING[]".into(), "10".into()));
        let r = |t: &str, l: &str| render_type(&ColumnDef { data_type: t.into(), length: l.into(), ..Default::default() }).unwrap();
        assert_eq!(r("CHARACTER VARYING", "255"), "CHARACTER VARYING(255)");
        assert_eq!(r("NUMERIC", "10, 2"), "NUMERIC(10,2)");
        assert_eq!(r("TIMESTAMP WITH TIME ZONE", "3"), "TIMESTAMP(3) WITH TIME ZONE");
        assert_eq!(r("CHARACTER VARYING[]", "10"), "CHARACTER VARYING(10)[]");
        assert_eq!(r("TEXT", ""), "TEXT");
        assert!(render_type(&ColumnDef { data_type: "int; DROP TABLE x".into(), ..Default::default() }).is_err());
        assert!(render_type(&ColumnDef { data_type: "TEXT".into(), length: "1)".into(), ..Default::default() }).is_err());
    }

    #[test]
    fn default_parsing() {
        assert_eq!(parse_pg_default(None, true), ("null".into(), String::new()));
        assert_eq!(parse_pg_default(None, false), ("none".into(), String::new()));
        assert_eq!(parse_pg_default(Some("'aktif'::character varying".into()), false), ("value".into(), "aktif".into()));
        assert_eq!(parse_pg_default(Some("'it''s'::text".into()), false), ("value".into(), "it's".into()));
        assert_eq!(parse_pg_default(Some("0".into()), false), ("value".into(), "0".into()));
        assert_eq!(parse_pg_default(Some("now()".into()), false), ("expr".into(), "now()".into()));
        assert_eq!(parse_pg_default(Some("nextval('s_id_seq'::regclass)".into()), false).0, "expr");
        assert_eq!(parse_pg_default(Some("NULL::integer".into()), true).0, "null");
    }

    #[test]
    fn create_plan() {
        let p = plan_create("hr", &design()).unwrap();
        assert_eq!(p.statements.len(), 2);
        let create = &p.statements[0];
        assert!(create.starts_with("CREATE TABLE \"hr\".\"pegawai\" ("), "{create}");
        assert!(create.contains("\"id\" BIGINT GENERATED BY DEFAULT AS IDENTITY NOT NULL"), "{create}");
        assert!(create.contains("\"nama\" CHARACTER VARYING(100) NOT NULL"), "{create}");
        assert!(create.contains("\"status\" TEXT DEFAULT 'aktif'"), "{create}");
        assert!(create.contains("CONSTRAINT \"pegawai_pkey\" PRIMARY KEY (\"id\")"), "{create}");
        assert_eq!(p.statements[1], "CREATE INDEX \"idx_nama\" ON \"hr\".\"pegawai\" (\"nama\")");
        assert!(!p.needs_confirm);
    }

    #[test]
    fn create_rejects_bad_input() {
        let mut d = design();
        d.columns.push(col("nama", "TEXT"));
        assert!(plan_create("hr", &d).unwrap_err().contains("lebih dari sekali"));
        let mut d = design();
        d.indexes[1].columns = vec!["nama(10)".into()];
        assert!(plan_create("hr", &d).is_err());
        let mut d = design();
        d.indexes[1].kind = "FULLTEXT".into();
        assert!(plan_create("hr", &d).unwrap_err().contains("tidak didukung"));
        let mut d = design();
        d.name = "x".repeat(64);
        assert!(plan_create("hr", &d).is_err());
        let mut d = design();
        d.columns[2].default_kind = "expr".into();
        d.columns[2].default_value = "1; DROP TABLE x".into();
        assert!(plan_create("hr", &d).is_err());
    }

    #[test]
    fn alter_without_changes_is_empty() {
        let old = as_loaded(design());
        let p = plan_alter("hr", &old, &old).unwrap();
        assert!(p.statements.is_empty(), "{:?}", p.statements);
        assert!(!p.needs_confirm);
    }

    #[test]
    fn alter_add_modify_drop() {
        let old = as_loaded(design());
        let mut d = old.clone();
        d.columns[1].length = "200".into(); // ubah tipe
        d.columns[2].default_kind = "none".into(); // hapus default
        d.columns[2].nullable = false; // jadi NOT NULL
        d.columns.push(ColumnDef {
            default_kind: "expr".into(),
            default_value: "now()".into(),
            ..col("dibuat", "TIMESTAMP WITH TIME ZONE")
        });
        d.indexes.retain(|i| i.name != "idx_nama");
        let p = plan_alter("hr", &old, &d).unwrap();
        let all = p.statements.join("\n");
        assert!(all.contains("DROP INDEX \"hr\".\"idx_nama\""), "{all}");
        assert!(all.contains("ALTER COLUMN \"nama\" TYPE CHARACTER VARYING(200) USING \"nama\"::CHARACTER VARYING(200)"), "{all}");
        assert!(all.contains("ALTER COLUMN \"status\" DROP DEFAULT"), "{all}");
        assert!(all.contains("ALTER COLUMN \"status\" SET NOT NULL"), "{all}");
        assert!(all.contains("ADD COLUMN \"dibuat\" TIMESTAMP WITH TIME ZONE DEFAULT now()"), "{all}");
        assert!(p.needs_confirm, "perubahan tipe harus butuh konfirmasi");
        // Urutan: DROP INDEX lebih dulu daripada perubahan kolom.
        assert!(all.find("DROP INDEX").unwrap() < all.find("ALTER COLUMN").unwrap());
    }

    #[test]
    fn alter_rename_column_keeps_index_untouched() {
        let old = as_loaded(design());
        let mut d = old.clone();
        d.columns[1].name = "nama_lengkap".into();
        d.indexes[1].columns = vec!["nama_lengkap".into()];
        let p = plan_alter("hr", &old, &d).unwrap();
        assert_eq!(p.statements, vec!["ALTER TABLE \"hr\".\"pegawai\" RENAME COLUMN \"nama\" TO \"nama_lengkap\""]);
    }

    #[test]
    fn alter_drop_column_and_primary_key_need_confirm() {
        let old = as_loaded(design());
        let mut d = old.clone();
        d.columns.remove(2);
        let p = plan_alter("hr", &old, &d).unwrap();
        assert_eq!(p.statements, vec!["ALTER TABLE \"hr\".\"pegawai\" DROP COLUMN \"status\""]);
        assert!(p.needs_confirm);
        let mut d = old.clone();
        d.indexes.remove(0);
        let p = plan_alter("hr", &old, &d).unwrap();
        assert!(p.statements[0].contains("DROP CONSTRAINT \"pegawai_pkey\""), "{:?}", p.statements);
        assert!(p.needs_confirm);
    }

    #[test]
    fn alter_identity_toggle_and_table_rename() {
        let old = as_loaded(design());
        let mut d = old.clone();
        d.columns[0].auto_increment = false;
        d.name = "karyawan".into();
        let p = plan_alter("hr", &old, &d).unwrap();
        assert_eq!(p.statements[0], "ALTER TABLE \"hr\".\"pegawai\" RENAME TO \"karyawan\"");
        assert!(
            p.statements.iter().any(|s| s == "ALTER TABLE \"hr\".\"karyawan\" ALTER COLUMN \"id\" DROP IDENTITY"),
            "{:?}",
            p.statements
        );
    }

    #[test]
    fn fk_render_and_changes() {
        let mut d = design();
        d.fks.push(FkDef {
            name: "fk_dept".into(),
            columns: vec!["status".into()],
            ref_table: "ref.departemen".into(),
            ref_columns: vec!["kode".into()],
            on_delete: "CASCADE".into(),
            on_update: "NO ACTION".into(),
            ..Default::default()
        });
        let p = plan_create("hr", &d).unwrap();
        assert!(
            p.statements[0]
                .contains("CONSTRAINT \"fk_dept\" FOREIGN KEY (\"status\") REFERENCES \"ref\".\"departemen\" (\"kode\") ON DELETE CASCADE"),
            "{}",
            p.statements[0]
        );
        assert!(!p.statements[0].contains("ON UPDATE"));
        let old = as_loaded(d.clone());
        let mut n = old.clone();
        n.fks[0].on_delete = "SET NULL".into();
        let p = plan_alter("hr", &old, &n).unwrap();
        assert_eq!(p.statements.len(), 2);
        assert!(p.statements[0].contains("DROP CONSTRAINT \"fk_dept\"") && p.statements[1].contains("ADD CONSTRAINT \"fk_dept\""));
    }

    #[test]
    fn fk_plain_reference_uses_same_schema_not_search_path() {
        let f = FkDef {
            name: "fk".into(),
            columns: vec!["a".into()],
            ref_table: "dept".into(),
            ref_columns: vec!["id".into()],
            ..Default::default()
        };
        assert!(render_fk("hr", &f).unwrap().contains("REFERENCES \"hr\".\"dept\" (\"id\")"));
        assert!(same_fk("hr", &f, &f));
    }

    #[test]
    fn schema_helpers_are_safe() {
        assert_eq!(create_schema_sql("hr").unwrap(), "CREATE SCHEMA \"hr\"");
        assert!(create_schema_sql("pg_catalog").is_err());
        assert!(drop_schema_sql("information_schema").is_err());
        assert!(drop_schema_sql("pg_toast").is_err());
        assert_eq!(drop_schema_sql("hr\"; DROP").unwrap(), "DROP SCHEMA \"hr\"\"; DROP\"");
        assert_eq!(drop_table_sql("hr", "t"), "DROP TABLE \"hr\".\"t\"");
    }

    #[test]
    fn alter_concurrently_indexes_and_constraints() {
        let old = as_loaded(design());
        let mut d = old.clone();
        d.index_concurrently = true;
        // Tabel baru tidak pernah memakai CONCURRENTLY.
        let mut create_d = design();
        create_d.index_concurrently = true;
        assert!(!plan_create("hr", &create_d).unwrap().statements.iter().any(|s| is_concurrent_index_stmt(s)));

        // Hapus index lama, tambah index baru & UNIQUE, plus tambah kolom biasa.
        d.indexes.retain(|i| i.name != "idx_nama");
        d.indexes.push(IndexDef { name: "ix_status".into(), kind: "UNIQUE".into(), columns: vec!["status".into()], ..Default::default() });
        d.columns.push(col("catatan", "TEXT"));
        let p = plan_alter("hr", &old, &d).unwrap();
        assert_eq!(p.statements[0], "DROP INDEX CONCURRENTLY \"hr\".\"idx_nama\"");
        assert!(p.statements.iter().any(|s| s == "ALTER TABLE \"hr\".\"pegawai\" ADD COLUMN \"catatan\" TEXT"), "{:?}", p.statements);
        assert!(
            p.statements.iter().any(|s| s == "CREATE UNIQUE INDEX CONCURRENTLY \"ix_status\" ON \"hr\".\"pegawai\" (\"status\")"),
            "{:?}",
            p.statements
        );
        assert!(p.warnings.iter().any(|w| w.level == "warn" && w.message.contains("CONCURRENTLY")), "{:?}", p.warnings);

        // PRIMARY KEY / constraint-backed index tetap non-concurrent + beri info.
        let mut d_pk = old.clone();
        d_pk.index_concurrently = true;
        d_pk.indexes[0].columns.push("nama".into());
        let p_pk = plan_alter("hr", &old, &d_pk).unwrap();
        assert!(p_pk.statements.iter().any(|s| s.contains("ADD CONSTRAINT \"pegawai_pkey\" PRIMARY KEY")));
        assert!(p_pk.warnings.iter().any(|w| w.level == "info" && w.message.contains("constraint")));
    }
}

#[cfg(test)]
mod index_parse_tests {
    use super::*;

    #[test]
    fn parses_special_indexdefs() {
        let p = parse_indexdef("CREATE INDEX ix ON public.dok USING gin (nama gin_trgm_ops, lower((kode)::text)) INCLUDE (qty) WITH (fastupdate='off') WHERE (aktif AND (qty > 0))").unwrap();
        assert_eq!(p.method, "gin");
        assert_eq!(p.keys, vec!["nama gin_trgm_ops", "lower((kode)::text)"]);
        assert_eq!(p.include, vec!["qty"]);
        assert_eq!(p.options, "fastupdate='off'");
        assert_eq!(p.predicate, "(aktif AND (qty > 0))");
        let q = parse_indexdef("CREATE UNIQUE INDEX u ON s.t USING btree (a, \"B,c\" DESC NULLS LAST) TABLESPACE pg_default").unwrap();
        assert_eq!(q.keys, vec!["a", "\"B,c\" DESC NULLS LAST"]);
        assert!(parse_indexdef("CREATE UNIQUE INDEX u ON s.t USING btree (a) NULLS NOT DISTINCT").is_none());
        assert!(parse_indexdef("garbage").is_none());
    }

    #[test]
    fn raw_text_is_checked() {
        assert!(check_raw("x", "a > 1").is_ok());
        assert!(check_raw("x", "a; DROP TABLE t").is_err());
        assert!(check_raw("x", "a -- komentar").is_err());
        assert!(check_raw("x", "(a").is_err());
        assert!(check_raw("x", "a = ')'").is_ok());
    }
}
