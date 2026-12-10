//! DB Designer: buat/ubah/hapus database, tabel, kolom, index, dan foreign key.
//!
//! Prinsip keamanan:
//! - Struktur lama dibaca dari server, lalu dibandingkan dengan desain baru; hanya perbedaan yang
//!   dijadikan ALTER. Pratinjau SQL yang dilihat pengguna dihitung ulang saat eksekusi dan harus sama
//!   persis (bila struktur di server berubah di antara pratinjau & eksekusi, eksekusi ditolak).
//! - Semua bagian yang masuk ke SQL divalidasi: nama di-quote, tipe/engine/collation hanya
//!   huruf-angka-garis bawah, nilai ENUM/SET di-parse dan ditulis ulang, rule FK dari daftar tetap.
//! - Sesi eksekusi strict mode: ALTER yang akan memotong/merusak data ditolak server, bukan dipaksakan.
//! - Operasi destruktif (DROP kolom/index/tabel/database, ubah tipe) butuh konfirmasi eksplisit.

use crate::db::{self, fq, lit, q, row_strings};
use crate::store;
use mysql::prelude::*;
use mysql::Row;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ColumnDef {
    pub name: String,
    /// Nama kolom di server (None = kolom baru).
    #[serde(default)]
    pub original: Option<String>,
    pub data_type: String,
    #[serde(default)]
    pub length: String,
    #[serde(default)]
    pub unsigned: bool,
    #[serde(default)]
    pub zerofill: bool,
    #[serde(default)]
    pub nullable: bool,
    /// "none" | "null" | "value" | "expr"
    #[serde(default)]
    pub default_kind: String,
    #[serde(default)]
    pub default_value: String,
    #[serde(default)]
    pub auto_increment: bool,
    #[serde(default)]
    pub on_update: String,
    #[serde(default)]
    pub collation: String,
    #[serde(default)]
    pub comment: String,
    /// Bukan kosong = generated column (hanya bisa dihapus, tidak bisa diubah di designer).
    #[serde(default)]
    pub generated: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct IndexDef {
    pub name: String,
    #[serde(default)]
    pub original: Option<String>,
    /// "PRIMARY" | "UNIQUE" | "INDEX" | "FULLTEXT" | "SPATIAL"
    pub kind: String,
    /// Nama kolom, opsional dengan panjang prefix: "nama(10)".
    pub columns: Vec<String>,
    /// PostgreSQL: index ini ditopang constraint (PRIMARY KEY/UNIQUE) sehingga dihapus lewat `DROP CONSTRAINT`.
    #[serde(default)]
    pub constraint: bool,
    /// PostgreSQL: metode akses (`btree` bila kosong, `hash`, `gin`, `gist`, `spgist`, `brin`, atau dari ekstensi).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    /// PostgreSQL: kolom `INCLUDE (...)` (covering index).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    /// PostgreSQL: kondisi index parsial (`WHERE ...`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub predicate: String,
    /// PostgreSQL: parameter penyimpanan, isi `WITH (...)` (mis. `fillfactor=70`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub options: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FkDef {
    pub name: String,
    #[serde(default)]
    pub original: Option<String>,
    pub columns: Vec<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    #[serde(default)]
    pub on_delete: String,
    #[serde(default)]
    pub on_update: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct TableDesign {
    pub name: String,
    /// Nama tabel di server (None = tabel baru).
    #[serde(default)]
    pub original: Option<String>,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub collation: String,
    #[serde(default)]
    pub comment: String,
    pub columns: Vec<ColumnDef>,
    #[serde(default)]
    pub indexes: Vec<IndexDef>,
    #[serde(default)]
    pub fks: Vec<FkDef>,
    /// PostgreSQL: jalankan CREATE/DROP INDEX dengan `CONCURRENTLY` di luar transaksi agar tidak mengunci tulis.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub index_concurrently: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Warning {
    /// "danger" (butuh konfirmasi) | "warn" | "info"
    pub level: String,
    pub message: String,
}

fn w(level: &str, message: impl Into<String>) -> Warning {
    Warning { level: level.into(), message: message.into() }
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub statements: Vec<String>,
    pub warnings: Vec<Warning>,
    pub needs_confirm: bool,
}

// --------------------------------------------------------------------------
// Validasi
// --------------------------------------------------------------------------

pub fn check_name(kind: &str, n: &str) -> Result<(), String> {
    if n.trim().is_empty() {
        return Err(format!("Nama {kind} wajib diisi."));
    }
    if n.chars().count() > 64 {
        return Err(format!("Nama {kind} '{n}' lebih dari 64 karakter."));
    }
    if n.ends_with(' ') || n.contains('\0') {
        return Err(format!("Nama {kind} '{n}' tidak boleh diakhiri spasi atau berisi karakter NUL."));
    }
    if kind == "database" && (n.contains('/') || n.contains('\\') || n.contains('.')) {
        return Err("Nama database tidak boleh berisi '/', '\\' atau '.'.".into());
    }
    Ok(())
}

fn is_word(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

const TYPES: &[&str] = &[
    "TINYINT",
    "SMALLINT",
    "MEDIUMINT",
    "INT",
    "INTEGER",
    "BIGINT",
    "DECIMAL",
    "NUMERIC",
    "FLOAT",
    "DOUBLE",
    "REAL",
    "BIT",
    "BOOLEAN",
    "BOOL",
    "SERIAL",
    "CHAR",
    "VARCHAR",
    "BINARY",
    "VARBINARY",
    "TINYTEXT",
    "TEXT",
    "MEDIUMTEXT",
    "LONGTEXT",
    "TINYBLOB",
    "BLOB",
    "MEDIUMBLOB",
    "LONGBLOB",
    "ENUM",
    "SET",
    "DATE",
    "TIME",
    "DATETIME",
    "TIMESTAMP",
    "YEAR",
    "JSON",
    "UUID",
    "INET4",
    "INET6",
    "GEOMETRY",
    "POINT",
    "LINESTRING",
    "POLYGON",
    "MULTIPOINT",
    "MULTILINESTRING",
    "MULTIPOLYGON",
    "GEOMETRYCOLLECTION",
];

fn is_string_type(t: &str) -> bool {
    matches!(t, "CHAR" | "VARCHAR" | "TINYTEXT" | "TEXT" | "MEDIUMTEXT" | "LONGTEXT" | "ENUM" | "SET")
}

/// Parse "'a','b''c'" -> ["a", "b'c"].
pub fn parse_enum_values(s: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut chars = s.trim().chars().peekable();
    loop {
        while chars.peek().map(|c| c.is_whitespace()).unwrap_or(false) {
            chars.next();
        }
        if chars.next() != Some('\'') {
            return Err("Nilai ENUM/SET harus berbentuk 'a','b','c'.".into());
        }
        let mut v = String::new();
        loop {
            match chars.next() {
                None => return Err("Tanda kutip nilai ENUM/SET tidak ditutup.".into()),
                Some('\'') if chars.peek() == Some(&'\'') => {
                    chars.next();
                    v.push('\'');
                }
                Some('\'') => break,
                Some('\\') => {
                    if let Some(n) = chars.next() {
                        v.push(n);
                    }
                }
                Some(c) => v.push(c),
            }
        }
        out.push(v);
        while chars.peek().map(|c| c.is_whitespace()).unwrap_or(false) {
            chars.next();
        }
        match chars.next() {
            None => break,
            Some(',') => continue,
            Some(_) => return Err("Nilai ENUM/SET dipisah koma: 'a','b'.".into()),
        }
    }
    if out.is_empty() {
        return Err("ENUM/SET butuh minimal 1 nilai.".into());
    }
    Ok(out)
}

fn render_length(c: &ColumnDef) -> Result<String, String> {
    let t = c.data_type.to_uppercase();
    let l = c.length.trim();
    if l.is_empty() {
        if matches!(t.as_str(), "ENUM" | "SET") {
            return Err(format!("Kolom '{}': isi daftar nilai {t}, mis. 'aktif','nonaktif'.", c.name));
        }
        if t == "VARCHAR" || t == "VARBINARY" {
            return Err(format!("Kolom '{}': {t} wajib punya panjang, mis. 255.", c.name));
        }
        return Ok(String::new());
    }
    if matches!(t.as_str(), "ENUM" | "SET") {
        let vals = parse_enum_values(l).map_err(|e| format!("Kolom '{}': {e}", c.name))?;
        return Ok(format!("({})", vals.iter().map(|v| lit(v)).collect::<Vec<_>>().join(",")));
    }
    if !l.chars().all(|ch| ch.is_ascii_digit() || ch == ',' || ch == ' ') {
        return Err(format!("Kolom '{}': panjang '{l}' tidak valid (angka, atau 'presisi,skala' untuk DECIMAL).", c.name));
    }
    Ok(format!("({})", l.replace(' ', "")))
}

fn split_prefix(col: &str) -> (&str, Option<&str>) {
    if let Some(open) = col.rfind('(') {
        if col.ends_with(')') {
            let n = &col[open + 1..col.len() - 1];
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                return (&col[..open], Some(n));
            }
        }
    }
    (col, None)
}

fn render_key_cols(cols: &[String]) -> String {
    cols.iter()
        .map(|c| match split_prefix(c) {
            (n, Some(p)) => format!("{}({p})", q(n)),
            (n, None) => q(n),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_ref(table: &str) -> String {
    match table.split_once('.') {
        Some((d, t)) => fq(d, t),
        None => q(table),
    }
}

pub fn render_column(c: &ColumnDef, table_collation: &str) -> Result<String, String> {
    check_name("kolom", &c.name)?;
    let t = c.data_type.trim().to_uppercase();
    if !TYPES.contains(&t.as_str()) {
        return Err(format!("Kolom '{}': tipe '{}' tidak dikenal.", c.name, c.data_type));
    }
    let mut s = format!("{} {t}{}", q(&c.name), render_length(c)?);
    if c.unsigned {
        s.push_str(" UNSIGNED");
    }
    if c.zerofill {
        s.push_str(" ZEROFILL");
    }
    if !c.collation.is_empty() && c.collation != table_collation && is_string_type(&t) {
        if !is_word(&c.collation) {
            return Err(format!("Kolom '{}': collation tidak valid.", c.name));
        }
        s.push_str(&format!(" COLLATE {}", c.collation));
    }
    s.push_str(if c.nullable { " NULL" } else { " NOT NULL" });
    match c.default_kind.as_str() {
        "" | "none" => {}
        "null" => {
            if !c.nullable {
                return Err(format!("Kolom '{}': DEFAULT NULL butuh kolom yang boleh NULL.", c.name));
            }
            s.push_str(" DEFAULT NULL");
        }
        "value" => s.push_str(&format!(" DEFAULT {}", lit(&c.default_value))),
        "expr" => {
            let e = c.default_value.trim();
            if e.is_empty() || e.contains(';') || e.contains("--") || e.contains("/*") {
                return Err(format!("Kolom '{}': ekspresi DEFAULT tidak valid.", c.name));
            }
            s.push_str(&format!(" DEFAULT {e}"));
        }
        other => return Err(format!("Jenis default '{other}' tidak dikenal.")),
    }
    if !c.on_update.is_empty() {
        let u = c.on_update.to_uppercase().replace(' ', "");
        let ok = u == "CURRENT_TIMESTAMP"
            || u == "CURRENT_TIMESTAMP()"
            || (u.starts_with("CURRENT_TIMESTAMP(") && u.ends_with(')') && u[18..u.len() - 1].chars().all(|c| c.is_ascii_digit()));
        if !ok {
            return Err(format!("Kolom '{}': ON UPDATE hanya mendukung CURRENT_TIMESTAMP.", c.name));
        }
        s.push_str(&format!(" ON UPDATE {u}"));
    }
    if c.auto_increment {
        s.push_str(" AUTO_INCREMENT");
    }
    if !c.comment.is_empty() {
        s.push_str(&format!(" COMMENT {}", lit(&c.comment)));
    }
    Ok(s)
}

fn render_index(i: &IndexDef) -> Result<String, String> {
    if i.columns.is_empty() {
        return Err(format!("Index '{}' belum punya kolom.", i.name));
    }
    let cols = render_key_cols(&i.columns);
    Ok(match i.kind.as_str() {
        "PRIMARY" => format!("PRIMARY KEY ({cols})"),
        "UNIQUE" => format!("UNIQUE KEY {} ({cols})", q(&i.name)),
        "INDEX" => format!("KEY {} ({cols})", q(&i.name)),
        "FULLTEXT" => format!("FULLTEXT KEY {} ({cols})", q(&i.name)),
        "SPATIAL" => format!("SPATIAL KEY {} ({cols})", q(&i.name)),
        k => return Err(format!("Jenis index '{k}' tidak dikenal.")),
    })
}

const FK_RULES: &[&str] = &["RESTRICT", "CASCADE", "SET NULL", "NO ACTION", "SET DEFAULT"];

fn render_fk(f: &FkDef) -> Result<String, String> {
    check_name("foreign key", &f.name)?;
    if f.columns.is_empty() || f.columns.len() != f.ref_columns.len() {
        return Err(format!("Foreign key '{}': jumlah kolom dan kolom referensi harus sama dan tidak kosong.", f.name));
    }
    if f.ref_table.trim().is_empty() {
        return Err(format!("Foreign key '{}': pilih tabel referensi.", f.name));
    }
    let mut s = format!(
        "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({})",
        q(&f.name),
        render_key_cols(&f.columns),
        render_ref(&f.ref_table),
        render_key_cols(&f.ref_columns)
    );
    for (kw, rule) in [("ON DELETE", &f.on_delete), ("ON UPDATE", &f.on_update)] {
        let r = rule.trim().to_uppercase();
        if r.is_empty() || r == "RESTRICT" {
            continue;
        }
        if !FK_RULES.contains(&r.as_str()) {
            return Err(format!("Foreign key '{}': aturan {kw} '{r}' tidak dikenal.", f.name));
        }
        s.push_str(&format!(" {kw} {r}"));
    }
    Ok(s)
}

fn validate(d: &TableDesign) -> Result<Vec<Warning>, String> {
    check_name("tabel", &d.name)?;
    if d.columns.is_empty() {
        return Err("Tabel butuh minimal 1 kolom.".into());
    }
    let mut warnings = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for c in &d.columns {
        if !seen.insert(c.name.to_lowercase()) {
            return Err(format!("Nama kolom '{}' dipakai lebih dari sekali.", c.name));
        }
    }
    let has_col = |n: &str| d.columns.iter().any(|c| c.name.eq_ignore_ascii_case(split_prefix(n).0));
    let mut idx_names = std::collections::HashSet::new();
    let mut primaries = 0;
    for i in &d.indexes {
        if i.kind == "PRIMARY" {
            primaries += 1;
        } else {
            check_name("index", &i.name)?;
            if !idx_names.insert(i.name.to_lowercase()) {
                return Err(format!("Nama index '{}' dipakai lebih dari sekali.", i.name));
            }
        }
        for c in &i.columns {
            if !has_col(c) {
                return Err(format!("Index '{}' memakai kolom '{c}' yang tidak ada.", i.name));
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
    let ai: Vec<&ColumnDef> = d.columns.iter().filter(|c| c.auto_increment).collect();
    if ai.len() > 1 {
        return Err("Hanya boleh ada satu kolom AUTO_INCREMENT.".into());
    }
    if let Some(c) = ai.first() {
        let first_in_key =
            d.indexes.iter().any(|i| i.columns.first().map(|f| split_prefix(f).0.eq_ignore_ascii_case(&c.name)).unwrap_or(false));
        if !first_in_key {
            return Err(format!("Kolom AUTO_INCREMENT '{}' harus menjadi kolom pertama di PRIMARY KEY atau sebuah index.", c.name));
        }
    }
    if primaries == 0 {
        warnings
            .push(w("warn", "Tabel tidak punya PRIMARY KEY. Disarankan selalu ada (replikasi, Laravel/Eloquent, verifikasi transfer)."));
    }
    if !d.engine.is_empty() && !is_word(&d.engine) {
        return Err("Engine tidak valid.".into());
    }
    if !d.collation.is_empty() && !is_word(&d.collation) {
        return Err("Collation tabel tidak valid.".into());
    }
    if !d.engine.is_empty() && !d.engine.eq_ignore_ascii_case("InnoDB") {
        warnings.push(w("warn", format!("Engine {} tidak mendukung transaksi/foreign key. InnoDB disarankan.", d.engine)));
    }
    Ok(warnings)
}

fn table_options(d: &TableDesign) -> String {
    let mut o = String::new();
    if !d.engine.is_empty() {
        o.push_str(&format!(" ENGINE={}", d.engine));
    }
    if !d.collation.is_empty() {
        o.push_str(&format!(" DEFAULT COLLATE={}", d.collation));
    }
    if !d.comment.is_empty() {
        o.push_str(&format!(" COMMENT={}", lit(&d.comment)));
    }
    o
}

// --------------------------------------------------------------------------
// Rencana SQL (CREATE / ALTER)
// --------------------------------------------------------------------------

pub fn plan_create(db_name: &str, d: &TableDesign) -> Result<Plan, String> {
    let mut warnings = validate(d)?;
    let mut parts = Vec::new();
    for c in &d.columns {
        if !c.generated.is_empty() {
            return Err(format!("Kolom generated '{}' tidak bisa dibuat dari designer.", c.name));
        }
        parts.push(format!("  {}", render_column(c, &d.collation)?));
    }
    for i in &d.indexes {
        parts.push(format!("  {}", render_index(i)?));
    }
    for f in &d.fks {
        parts.push(format!("  {}", render_fk(f)?));
    }
    let sql = format!("CREATE TABLE {} (\n{}\n){}", fq(db_name, &d.name), parts.join(",\n"), table_options(d));
    warnings.push(w("info", format!("Tabel baru {} akan dibuat.", d.name)));
    Ok(Plan { statements: vec![sql], warnings, needs_confirm: false })
}

pub fn plan_alter(db_name: &str, old: &TableDesign, d: &TableDesign) -> Result<Plan, String> {
    let mut warnings = validate(d)?;
    let mut statements = Vec::new();
    let mut danger = false;
    let mut table = old.name.clone();

    if d.name != old.name {
        statements.push(format!("RENAME TABLE {} TO {}", fq(db_name, &old.name), fq(db_name, &d.name)));
        warnings.push(w(
            "warn",
            format!("Tabel {} diganti nama menjadi {}. Query/aplikasi yang memakai nama lama akan gagal.", old.name, d.name),
        ));
        table = d.name.clone();
    }
    let target = fq(db_name, &table);

    // ---- Foreign key yang dihapus/berubah: dilepas lebih dulu (statement terpisah)
    let mut fk_drop = Vec::new();
    let mut fk_add = Vec::new();
    for of in &old.fks {
        match d.fks.iter().find(|f| f.original.as_deref() == Some(&of.name)) {
            Some(nf) if render_fk(nf)? == render_fk(of)? => {}
            Some(_) => fk_drop.push(format!("DROP FOREIGN KEY {}", q(&of.name))),
            None => {
                fk_drop.push(format!("DROP FOREIGN KEY {}", q(&of.name)));
                warnings.push(w("warn", format!("Foreign key {} dihapus.", of.name)));
            }
        }
    }
    for nf in &d.fks {
        let unchanged = nf
            .original
            .as_ref()
            .and_then(|o| old.fks.iter().find(|f| &f.name == o))
            .map(|of| render_fk(of).ok() == render_fk(nf).ok())
            .unwrap_or(false);
        if !unchanged {
            fk_add.push(format!("ADD {}", render_fk(nf)?));
        }
    }
    if !fk_drop.is_empty() {
        statements.push(format!("ALTER TABLE {target}\n  {}", fk_drop.join(",\n  ")));
    }

    let mut clauses = Vec::new();

    // ---- Kolom dihapus
    for oc in &old.columns {
        if !d.columns.iter().any(|c| c.original.as_deref() == Some(&oc.name)) {
            clauses.push(format!("DROP COLUMN {}", q(&oc.name)));
            warnings.push(w("danger", format!("Kolom {} beserta SELURUH datanya akan dihapus permanen.", oc.name)));
            danger = true;
        }
    }
    // ---- Index dihapus / berubah
    let mut idx_add = Vec::new();
    for oi in &old.indexes {
        let ni = d.indexes.iter().find(|i| i.original.as_deref() == Some(&oi.name));
        let same = ni.map(|ni| ni.kind == oi.kind && ni.columns == oi.columns && ni.name == oi.name).unwrap_or(false);
        if !same {
            clauses.push(if oi.kind == "PRIMARY" { "DROP PRIMARY KEY".to_string() } else { format!("DROP INDEX {}", q(&oi.name)) });
            if ni.is_none() {
                warnings.push(w("warn", format!("Index {} dihapus — query yang memakainya bisa melambat.", oi.name)));
            }
            if oi.kind == "PRIMARY" {
                warnings.push(w("danger", "PRIMARY KEY diubah/dihapus."));
                danger = true;
            }
        }
    }
    for ni in &d.indexes {
        let same = ni
            .original
            .as_ref()
            .and_then(|o| old.indexes.iter().find(|i| &i.name == o))
            .map(|oi| ni.kind == oi.kind && ni.columns == oi.columns && ni.name == oi.name)
            .unwrap_or(false);
        if !same {
            idx_add.push(format!("ADD {}", render_index(ni)?));
            if ni.kind == "UNIQUE" || ni.kind == "PRIMARY" {
                warnings.push(w(
                    "info",
                    format!("Index {} {} akan gagal bila sudah ada data duplikat — data tidak akan diubah.", ni.kind, ni.name),
                ));
            }
        }
    }

    // ---- Kolom: ubah / pindah / tambah (urut sesuai desain baru)
    let kept_old: Vec<&str> =
        old.columns.iter().map(|c| c.name.as_str()).filter(|n| d.columns.iter().any(|c| c.original.as_deref() == Some(n))).collect();
    let kept_new: Vec<&str> = d.columns.iter().filter_map(|c| c.original.as_deref()).collect();
    for (i, c) in d.columns.iter().enumerate() {
        let pos = if i == 0 { "FIRST".to_string() } else { format!("AFTER {}", q(&d.columns[i - 1].name)) };
        match &c.original {
            None => {
                if !c.generated.is_empty() {
                    return Err(format!("Kolom generated '{}' tidak bisa dibuat dari designer.", c.name));
                }
                clauses.push(format!("ADD COLUMN {} {pos}", render_column(c, &d.collation)?));
                if !c.nullable && c.default_kind != "value" && c.default_kind != "expr" && !c.auto_increment {
                    warnings.push(w(
                        "info",
                        format!("Kolom baru {} NOT NULL tanpa default: baris lama akan berisi nilai kosong/0 dari server.", c.name),
                    ));
                }
            }
            Some(orig) => {
                let oc = old
                    .columns
                    .iter()
                    .find(|x| &x.name == orig)
                    .ok_or_else(|| format!("Kolom asal '{orig}' tidak ditemukan di server — muat ulang tabel."))?;
                let pred_old = kept_old.iter().position(|n| n == orig).and_then(|p| p.checked_sub(1)).map(|p| kept_old[p]);
                let pred_new = kept_new.iter().position(|n| n == orig).and_then(|p| p.checked_sub(1)).map(|p| kept_new[p]);
                let moved = pred_old != pred_new;
                if !c.generated.is_empty() {
                    let mut probe = oc.clone();
                    probe.original = c.original.clone();
                    if *c != probe || moved {
                        return Err(format!("Kolom generated '{}' tidak bisa diubah atau dipindah dari designer.", c.name));
                    }
                    continue;
                }
                let old_sql = render_column(oc, &old.collation)?;
                let new_sql = render_column(c, &d.collation)?;
                if old_sql != new_sql || moved {
                    clauses.push(format!("CHANGE COLUMN {} {new_sql}{}", q(orig), if moved { format!(" {pos}") } else { String::new() }));
                    if c.name != oc.name {
                        warnings.push(w("warn", format!("Kolom {} diganti nama menjadi {}.", oc.name, c.name)));
                    }
                    if c.data_type.to_uppercase() != oc.data_type.to_uppercase() || c.length != oc.length || c.unsigned != oc.unsigned {
                        warnings.push(w("danger", format!(
                            "Tipe kolom {} berubah: {}{} → {}{}. Server menolak (strict mode) bila ada data yang tidak muat, tapi konversi nilai tetap terjadi pada data yang muat.",
                            c.name, oc.data_type, if oc.length.is_empty() { String::new() } else { format!("({})", oc.length) },
                            c.data_type, if c.length.is_empty() { String::new() } else { format!("({})", c.length) })));
                        danger = true;
                    }
                    if oc.nullable && !c.nullable {
                        warnings.push(w("warn", format!("Kolom {} menjadi NOT NULL: akan gagal bila masih ada baris NULL.", c.name)));
                    }
                }
            }
        }
    }
    clauses.extend(idx_add);

    if !d.engine.is_empty() && !d.engine.eq_ignore_ascii_case(&old.engine) {
        clauses.push(format!("ENGINE={}", d.engine));
        warnings.push(w("warn", format!("Engine {} → {}: tabel dibangun ulang (bisa lama untuk tabel besar).", old.engine, d.engine)));
    }
    if !d.collation.is_empty() && d.collation != old.collation {
        clauses.push(format!("DEFAULT COLLATE={}", d.collation));
        warnings.push(w("info", "Collation default tabel hanya berlaku untuk kolom teks baru; kolom yang sudah ada tidak dikonversi."));
    }
    if d.comment != old.comment {
        clauses.push(format!("COMMENT={}", lit(&d.comment)));
    }
    if !clauses.is_empty() {
        statements.push(format!("ALTER TABLE {target}\n  {}", clauses.join(",\n  ")));
    }
    for f in fk_add {
        statements.push(format!("ALTER TABLE {target}\n  {f}"));
        warnings.push(w("info", "Foreign key baru divalidasi terhadap seluruh data; gagal bila ada baris yatim."));
    }
    if statements.is_empty() {
        warnings.push(w("info", "Tidak ada perubahan."));
    }
    Ok(Plan { statements, warnings, needs_confirm: danger })
}

// --------------------------------------------------------------------------
// Membaca struktur dari server
// --------------------------------------------------------------------------

fn new_default_format(info: &db::ServerInfo) -> bool {
    info.is_mariadb && (info.major, info.minor, info.patch) >= (10, 2, 7)
}

fn unquote_default(s: &str) -> String {
    let inner = &s[1..s.len() - 1];
    let mut out = String::new();
    let mut it = inner.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\'' if it.peek() == Some(&'\'') => {
                it.next();
                out.push('\'');
            }
            '\\' => {
                if let Some(n) = it.next() {
                    out.push(match n {
                        'n' => '\n',
                        't' => '\t',
                        '0' => '\0',
                        o => o,
                    });
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn parse_default(raw: Option<String>, nullable: bool, new_fmt: bool) -> (String, String) {
    match (raw, new_fmt) {
        (None, true) => ("none".into(), String::new()),
        (None, false) => (if nullable { "null" } else { "none" }.into(), String::new()),
        (Some(s), true) if s == "NULL" => ("null".into(), String::new()),
        (Some(s), true) if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') => ("value".into(), unquote_default(&s)),
        (Some(s), true) => {
            if s.parse::<f64>().is_ok() {
                ("value".into(), s)
            } else {
                ("expr".into(), s)
            }
        }
        (Some(s), false) => {
            if s.to_uppercase().starts_with("CURRENT_TIMESTAMP") {
                ("expr".into(), s)
            } else {
                ("value".into(), s)
            }
        }
    }
}

fn parse_column_type(col_type: &str) -> (String, bool, bool) {
    let lower = col_type.to_lowercase();
    let length = match (col_type.find('('), col_type.rfind(')')) {
        (Some(a), Some(b)) if b > a => col_type[a + 1..b].to_string(),
        _ => String::new(),
    };
    (length, lower.contains(" unsigned"), lower.contains(" zerofill"))
}

pub fn load_table(conn: &mut impl Queryable, db_name: &str, table: &str) -> Result<TableDesign, String> {
    let info = db::server_info(conn)?;
    let new_fmt = new_default_format(&info);

    let t: Option<Row> = conn
        .exec_first(
            "SELECT IFNULL(ENGINE,''), IFNULL(TABLE_COLLATION,''), IFNULL(TABLE_COMMENT,'') \
             FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?",
            (db_name, table),
        )
        .map_err(db::err)?;
    let t = row_strings(&t.ok_or_else(|| format!("Tabel {db_name}.{table} tidak ditemukan."))?);

    let rows: Vec<Row> = conn
        .exec(
            "SELECT COLUMN_NAME, DATA_TYPE, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, EXTRA, \
             IFNULL(COLLATION_NAME,''), IFNULL(COLUMN_COMMENT,'') FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA=? AND TABLE_NAME=? ORDER BY ORDINAL_POSITION",
            (db_name, table),
        )
        .map_err(db::err)?;
    let mut columns = Vec::new();
    for r in &rows {
        let s = row_strings(r);
        let nullable = s[3].as_deref() == Some("YES");
        let extra = s[5].clone().unwrap_or_default();
        let el = extra.to_lowercase();
        let (length, unsigned, zerofill) = parse_column_type(&s[2].clone().unwrap_or_default());
        let (default_kind, default_value) = parse_default(s[4].clone(), nullable, new_fmt);
        let on_update =
            el.find("on update ").map(|i| extra[i + 10..].split_whitespace().next().unwrap_or("").to_uppercase()).unwrap_or_default();
        let generated = if el.contains("virtual") || el.contains("persistent") || el.contains("stored") || el.contains("generated") {
            extra.clone()
        } else {
            String::new()
        };
        let name = s[0].clone().unwrap_or_default();
        columns.push(ColumnDef {
            original: Some(name.clone()),
            name,
            data_type: s[1].clone().unwrap_or_default().to_uppercase(),
            length,
            unsigned,
            zerofill,
            nullable,
            default_kind,
            default_value,
            auto_increment: el.contains("auto_increment"),
            on_update,
            collation: s[6].clone().unwrap_or_default(),
            comment: s[7].clone().unwrap_or_default(),
            generated,
        });
    }

    // Index
    let idx: Vec<Row> = conn.query(format!("SHOW INDEX FROM {}", fq(db_name, table))).map_err(db::err)?;
    let mut indexes: Vec<IndexDef> = Vec::new();
    for r in &idx {
        let get = |name: &str| r.get_opt::<Option<String>, _>(name).and_then(|x| x.ok()).flatten();
        let key = get("Key_name").unwrap_or_default();
        let col = get("Column_name").unwrap_or_default();
        let sub = get("Sub_part");
        let non_unique = get("Non_unique").as_deref() == Some("1");
        let itype = get("Index_type").unwrap_or_default().to_uppercase();
        let kind = if key == "PRIMARY" {
            "PRIMARY"
        } else if itype == "FULLTEXT" {
            "FULLTEXT"
        } else if itype == "SPATIAL" {
            "SPATIAL"
        } else if !non_unique {
            "UNIQUE"
        } else {
            "INDEX"
        };
        let col = match sub {
            Some(p) if !p.is_empty() => format!("{col}({p})"),
            _ => col,
        };
        match indexes.iter_mut().find(|i| i.name == key) {
            Some(i) => i.columns.push(col),
            None => indexes.push(IndexDef {
                original: Some(key.clone()),
                name: key,
                kind: kind.into(),
                columns: vec![col],
                constraint: false,
                ..Default::default()
            }),
        }
    }

    // Foreign key
    let fkr: Vec<Row> = conn
        .exec(
            "SELECT k.CONSTRAINT_NAME, k.COLUMN_NAME, k.REFERENCED_TABLE_SCHEMA, k.REFERENCED_TABLE_NAME, \
             k.REFERENCED_COLUMN_NAME, IFNULL(r.DELETE_RULE,''), IFNULL(r.UPDATE_RULE,'') \
             FROM information_schema.KEY_COLUMN_USAGE k \
             LEFT JOIN information_schema.REFERENTIAL_CONSTRAINTS r \
               ON r.CONSTRAINT_SCHEMA=k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME=k.CONSTRAINT_NAME AND r.TABLE_NAME=k.TABLE_NAME \
             WHERE k.TABLE_SCHEMA=? AND k.TABLE_NAME=? AND k.REFERENCED_TABLE_NAME IS NOT NULL \
             ORDER BY k.CONSTRAINT_NAME, k.ORDINAL_POSITION",
            (db_name, table),
        )
        .map_err(db::err)?;
    let mut fks: Vec<FkDef> = Vec::new();
    for r in &fkr {
        let s = row_strings(r);
        let name = s[0].clone().unwrap_or_default();
        let ref_db = s[2].clone().unwrap_or_default();
        let ref_tbl = s[3].clone().unwrap_or_default();
        let ref_table = if ref_db == db_name { ref_tbl } else { format!("{ref_db}.{ref_tbl}") };
        match fks.iter_mut().find(|f| f.name == name) {
            Some(f) => {
                f.columns.push(s[1].clone().unwrap_or_default());
                f.ref_columns.push(s[4].clone().unwrap_or_default());
            }
            None => fks.push(FkDef {
                original: Some(name.clone()),
                name,
                columns: vec![s[1].clone().unwrap_or_default()],
                ref_table,
                ref_columns: vec![s[4].clone().unwrap_or_default()],
                on_delete: s[5].clone().unwrap_or_default(),
                on_update: s[6].clone().unwrap_or_default(),
            }),
        }
    }

    Ok(TableDesign {
        original: Some(table.to_string()),
        name: table.to_string(),
        engine: t[0].clone().unwrap_or_default(),
        collation: t[1].clone().unwrap_or_default(),
        comment: t[2].clone().unwrap_or_default(),
        columns,
        indexes,
        fks,
        index_concurrently: false,
    })
}

// --------------------------------------------------------------------------
// API
// --------------------------------------------------------------------------

#[derive(Serialize)]
pub struct Meta {
    pub server: db::ServerInfo,
    pub collations: Vec<(String, String, bool)>,
    pub engines: Vec<(String, bool)>,
    pub types: Vec<&'static str>,
}

pub fn meta(conn_id: &str) -> Result<Meta, String> {
    let c = store::get(conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        return Ok(Meta {
            server: crate::driver::server_info(&c)?,
            collations: vec![],
            engines: vec![("PostgreSQL".into(), true)],
            types: crate::designer_pg::PG_TYPES.to_vec(),
        });
    }
    if !c.is_mysql_family() {
        return Ok(Meta {
            server: crate::driver::server_info(&c)?,
            collations: vec![],
            engines: vec![(c.engine_kind().label().into(), true)],
            types: vec![],
        });
    }
    let mut conn = db::pooled(&c)?;
    let server = db::server_info(&mut conn)?;
    let rows: Vec<Row> = conn.query("SHOW COLLATION").map_err(db::err)?;
    let mut collations: Vec<(String, String, bool)> = rows
        .iter()
        .map(|r| {
            let s = row_strings(r);
            (s[0].clone().unwrap_or_default(), s[1].clone().unwrap_or_default(), s[3].as_deref() == Some("Yes"))
        })
        .collect();
    collations.sort();
    let er: Vec<Row> = conn.query("SHOW ENGINES").map_err(db::err)?;
    let engines = er
        .iter()
        .map(row_strings)
        .filter(|s| matches!(s[1].as_deref(), Some("YES") | Some("DEFAULT")))
        .map(|s| (s[0].clone().unwrap_or_default(), s[1].as_deref() == Some("DEFAULT")))
        .collect();
    Ok(Meta { server, collations, engines, types: TYPES.to_vec() })
}

pub fn load(conn_id: &str, db_name: &str, table: &str) -> Result<TableDesign, String> {
    let c = store::get(conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        return crate::designer_pg::load_table_full(&mut crate::driver::pg::connect(&c)?, db_name, table);
    }
    crate::driver::require_mysql_family(&c, "DB Designer")?;
    let mut conn = db::pooled(&c)?;
    load_table(&mut conn, db_name, table)
}

pub fn plan(conn_id: &str, db_name: &str, d: &TableDesign) -> Result<Plan, String> {
    let c = store::get(conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        return match &d.original {
            None => crate::designer_pg::plan_create(db_name, d),
            Some(orig) => {
                let old = crate::designer_pg::load_table_full(&mut crate::driver::pg::connect(&c)?, db_name, orig)?;
                crate::designer_pg::plan_alter(db_name, &old, d)
            }
        };
    }
    crate::driver::require_mysql_family(&c, "DB Designer")?;
    match &d.original {
        None => plan_create(db_name, d),
        Some(orig) => {
            let mut conn = db::pooled(&c)?;
            let old = load_table(&mut conn, db_name, orig)?;
            plan_alter(db_name, &old, d)
        }
    }
}

#[derive(Serialize)]
pub struct ApplyResult {
    pub executed: Vec<String>,
    pub error: Option<String>,
    pub failed_statement: Option<String>,
}

fn exec_strict(conn_id: &str, statements: &[String]) -> Result<ApplyResult, String> {
    let c = store::get(conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        return crate::designer_pg::exec_transaction(&c, statements);
    }
    let mut conn = db::pooled(&c)?;
    db::enforce_strict(&mut conn)?;
    let mut res = ApplyResult { executed: Vec::new(), error: None, failed_statement: None };
    for s in statements {
        match conn.query_drop(s) {
            Ok(_) => res.executed.push(s.clone()),
            Err(e) => {
                res.error = Some(e.to_string());
                res.failed_statement = Some(s.clone());
                break;
            }
        }
    }
    Ok(res)
}

/// Hanya untuk test integrasi: jalankan statement mentah lewat jalur transaksi yang sama dengan `apply`.
#[cfg(test)]
pub fn exec_pg_for_test(conn_id: &str, statements: &[String]) -> Result<ApplyResult, String> {
    exec_strict(conn_id, statements)
}

pub fn apply(conn_id: &str, db_name: &str, d: &TableDesign, expected: &[String], confirm: bool) -> Result<ApplyResult, String> {
    let p = plan(conn_id, db_name, d)?;
    if p.statements != expected {
        return Err("Struktur tabel di server berubah sejak pratinjau dibuat. Tinjau ulang pratinjau SQL.".into());
    }
    if p.needs_confirm && !confirm {
        return Err("Perubahan ini berisiko menghapus/mengubah data dan butuh konfirmasi.".into());
    }
    exec_strict(conn_id, &p.statements)
}

pub fn create_database(conn_id: &str, name: &str, collation: &str) -> Result<String, String> {
    let c = store::get(conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        let sql = crate::designer_pg::create_schema_sql(name)?;
        return match exec_strict(conn_id, std::slice::from_ref(&sql))?.error {
            Some(e) => Err(e),
            None => Ok(sql),
        };
    }
    crate::driver::require_mysql_family(&c, "Buat Database")?;
    check_name("database", name)?;
    if !collation.is_empty() && !is_word(collation) {
        return Err("Collation tidak valid.".into());
    }
    let sql = if collation.is_empty() {
        format!("CREATE DATABASE {}", q(name))
    } else {
        format!("CREATE DATABASE {} COLLATE {collation}", q(name))
    };
    let r = exec_strict(conn_id, std::slice::from_ref(&sql))?;
    match r.error {
        Some(e) => Err(e),
        None => Ok(sql),
    }
}

fn require_confirm(name: &str, confirm: &str) -> Result<(), String> {
    if name != confirm {
        return Err(format!("Konfirmasi tidak cocok: ketik '{name}' persis untuk melanjutkan."));
    }
    Ok(())
}

pub fn drop_database(conn_id: &str, name: &str, confirm: &str) -> Result<String, String> {
    let c = store::get(conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        require_confirm(name, confirm)?;
        let sql = crate::designer_pg::drop_schema_sql(name)?;
        return match exec_strict(conn_id, std::slice::from_ref(&sql))?.error {
            Some(e) => Err(e),
            None => Ok(sql),
        };
    }
    crate::driver::require_mysql_family(&c, "Hapus Database")?;
    require_confirm(name, confirm)?;
    if db::SYSTEM_DBS.contains(&name.to_lowercase().as_str()) {
        return Err("Database sistem tidak boleh dihapus.".into());
    }
    let sql = format!("DROP DATABASE {}", q(name));
    let r = exec_strict(conn_id, std::slice::from_ref(&sql))?;
    match r.error {
        Some(e) => Err(e),
        None => Ok(sql),
    }
}

pub fn drop_table(conn_id: &str, db_name: &str, table: &str, confirm: &str) -> Result<String, String> {
    let c = store::get(conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        require_confirm(table, confirm)?;
        let sql = crate::designer_pg::drop_table_sql(db_name, table);
        return match exec_strict(conn_id, std::slice::from_ref(&sql))?.error {
            Some(e) => Err(e),
            None => Ok(sql),
        };
    }
    crate::driver::require_mysql_family(&c, "Hapus Tabel")?;
    require_confirm(table, confirm)?;
    let sql = format!("DROP TABLE {}", fq(db_name, table));
    let r = exec_strict(conn_id, std::slice::from_ref(&sql))?;
    match r.error {
        Some(e) => Err(e),
        None => Ok(sql),
    }
}

pub fn show_create(conn_id: &str, db_name: &str, table: &str) -> Result<String, String> {
    crate::driver::show_create(&store::get(conn_id)?, db_name, table)
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct TableDataReq {
    pub conn_id: String,
    pub db_name: String,
    pub table: String,
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub limit: u64,
    #[serde(default)]
    pub sort_col: String,
    #[serde(default)]
    pub sort_dir: String,
    #[serde(default)]
    pub filter_col: String,
    #[serde(default)]
    pub filter_op: String,
    #[serde(default)]
    pub filter_val: String,
    #[serde(default)]
    pub tx_session: Option<String>,
}

#[derive(Serialize)]
pub struct DataPage {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub offset: u64,
    pub limit: u64,
    pub has_more: bool,
    pub total_filtered: Option<u64>,
    pub sort_col: String,
    pub sort_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit: Option<crate::grid::EditInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked_cells: Vec<(usize, usize)>,
}

fn is_text_searchable(c: &db::ColInfo) -> bool {
    c.class != "bin"
        && !matches!(
            c.data_type.as_str(),
            "geometry" | "point" | "linestring" | "polygon" | "multipoint" | "multilinestring" | "multipolygon" | "geometrycollection"
        )
}

/// Susun klausa `(WHERE, ORDER BY)` yang aman untuk grid data berdasarkan metadata kolom asli tabel & dialek engine.
pub fn build_data_clauses_for(engine: crate::driver::Engine, cols: &[db::ColInfo], req: &TableDataReq) -> Result<(String, String), String> {
    let find_col = |name: &str| cols.iter().find(|c| c.name == name);
    let qi = |ident: &str| engine.quote_ident(ident);
    let ql = |val: &str| engine.quote_lit(val);

    let order_sql = if req.sort_col.trim().is_empty() {
        String::new()
    } else {
        let sc = req.sort_col.trim();
        if find_col(sc).is_none() {
            return Err(format!("Kolom sortir '{sc}' tidak ditemukan di tabel."));
        }
        let dir = if req.sort_dir.eq_ignore_ascii_case("DESC") { "DESC" } else { "ASC" };
        format!(" ORDER BY {} {dir}", qi(sc))
    };

    let op = req.filter_op.trim();
    let fcol = req.filter_col.trim();
    let fval = req.filter_val.as_str();

    let where_sql = if op.is_empty() || (!matches!(op, "is_null" | "not_null") && fval.is_empty()) {
        String::new()
    } else {
        let expr = match op {
            "is_null" => {
                if find_col(fcol).is_none() {
                    return Err("Pilih kolom spesifik untuk filter IS NULL.".into());
                }
                format!("{} IS NULL", qi(fcol))
            }
            "not_null" => {
                if find_col(fcol).is_none() {
                    return Err("Pilih kolom spesifik untuk filter IS NOT NULL.".into());
                }
                format!("{} IS NOT NULL", qi(fcol))
            }
            "contains" => {
                let needle = ql(fval);
                if fcol.is_empty() {
                    let preds: Vec<String> =
                        cols.iter().filter(|c| is_text_searchable(c)).map(|c| engine.contains_pred(&qi(&c.name), &needle)).collect();
                    if preds.is_empty() {
                        "1 = 0".into()
                    } else {
                        format!("({})", preds.join(" OR "))
                    }
                } else {
                    if find_col(fcol).is_none() {
                        return Err(format!("Kolom filter '{fcol}' tidak ditemukan di tabel."));
                    }
                    engine.contains_pred(&qi(fcol), &needle)
                }
            }
            "starts" => {
                let needle = ql(fval);
                if fcol.is_empty() {
                    let preds: Vec<String> =
                        cols.iter().filter(|c| is_text_searchable(c)).map(|c| engine.starts_pred(&qi(&c.name), &needle)).collect();
                    if preds.is_empty() {
                        "1 = 0".into()
                    } else {
                        format!("({})", preds.join(" OR "))
                    }
                } else {
                    if find_col(fcol).is_none() {
                        return Err(format!("Kolom filter '{fcol}' tidak ditemukan di tabel."));
                    }
                    engine.starts_pred(&qi(fcol), &needle)
                }
            }
            "eq" | "neq" | "gt" | "lt" => {
                if find_col(fcol).is_none() {
                    return Err("Pilih kolom spesifik untuk operator perbandingan ini.".into());
                }
                let cmp = match op {
                    "eq" => "=",
                    "neq" => "!=",
                    "gt" => ">",
                    "lt" => "<",
                    _ => unreachable!(),
                };
                format!("{} {cmp} {}", qi(fcol), ql(fval))
            }
            other => return Err(format!("Operator filter '{other}' tidak dikenal.")),
        };
        format!(" WHERE {expr}")
    };

    Ok((where_sql, order_sql))
}

/// Susun klausa `(WHERE, ORDER BY)` yang aman untuk grid data berdasarkan metadata kolom asli tabel.
pub fn build_data_clauses(cols: &[db::ColInfo], req: &TableDataReq) -> Result<(String, String), String> {
    build_data_clauses_for(crate::driver::Engine::MariaDb, cols, req)
}

/// Batas karakter sel di tab Data. Kolom teks/JSON/biner dipotong DI SERVER ke `DATA_CELL_MAX + 1`
/// supaya LONGTEXT/LONGBLOB besar tidak ikut terunduh; nilai yang melewati batas ditandai terkunci
/// (tidak bisa diedit) karena isinya tidak lengkap.
pub(crate) const DATA_CELL_MAX: usize = 20000;

/// Ekspresi SELECT untuk satu kolom tab Data (MySQL/MariaDB).
fn mysql_data_select_expr(c: &db::ColInfo) -> String {
    if matches!(c.class.as_str(), "str" | "json" | "bin") {
        format!("LEFT({0}, {1}) AS {0}", q(&c.name), DATA_CELL_MAX + 1)
    } else {
        q(&c.name)
    }
}

/// Ubah nilai sel menjadi teks tampilan. `false` = sel tidak lengkap/biner sehingga tidak boleh diedit.
fn mysql_data_cell(v: &mysql::Value, is_bin: bool) -> (Option<String>, bool) {
    match v {
        mysql::Value::NULL => (None, true),
        mysql::Value::Bytes(b) => match std::str::from_utf8(b) {
            Ok(s) if !is_bin && s.chars().count() > DATA_CELL_MAX => {
                (Some(format!("{}… (lebih dari {DATA_CELL_MAX} karakter)", s.chars().take(DATA_CELL_MAX).collect::<String>())), false)
            }
            Ok(s) if !is_bin => (Some(s.to_string()), true),
            _ => {
                let hex: String = b.iter().take(64).map(|x| format!("{x:02X}")).collect();
                let more = if b.len() > DATA_CELL_MAX {
                    format!("… (lebih dari {DATA_CELL_MAX} byte)")
                } else if b.len() > 64 {
                    format!("… ({} byte)", b.len())
                } else {
                    String::new()
                };
                (Some(format!("0x{hex}{more}")), false)
            }
        },
        other => (db::vs(other), true),
    }
}

pub(crate) fn table_data_mysql(conn: &mut impl Queryable, c: &store::ConnConfig, req: &TableDataReq) -> Result<DataPage, String> {
    let limit = req.limit.clamp(1, 1000);
    let col_infos = db::columns(conn, &req.db_name, &req.table)?;
    let (where_sql, order_sql) = build_data_clauses(&col_infos, req)?;
    let cols: Vec<String> = col_infos.iter().map(|c| c.name.clone()).collect();
    let table_fq = fq(&req.db_name, &req.table);

    let total_filtered = if where_sql.is_empty() {
        None
    } else {
        conn.query_first(format!("SELECT COUNT(*) FROM {table_fq}{where_sql}")).map_err(db::err)?
    };
    let select = col_infos.iter().map(mysql_data_select_expr).collect::<Vec<_>>().join(", ");
    let sql = format!("SELECT {select} FROM {table_fq}{where_sql}{order_sql} LIMIT {} OFFSET {}", limit + 1, req.offset);
    let raw_rows: Vec<Row> = conn.query(sql).map_err(db::err)?;
    let has_more = raw_rows.len() as u64 > limit;
    let mut rows = Vec::with_capacity(limit as usize);
    let mut locked_cells = Vec::new();
    for (ri, r) in raw_rows.iter().take(limit as usize).enumerate() {
        let mut row_vals = Vec::with_capacity(r.len());
        for ci in 0..r.len() {
            let is_bin = col_infos.get(ci).is_some_and(|c| c.class == "bin");
            let (s, ok) = match r.as_ref(ci) {
                Some(v) => mysql_data_cell(v, is_bin),
                None => (None, true),
            };
            if !ok {
                locked_cells.push((ri, ci));
            }
            row_vals.push(s);
        }
        rows.push(row_vals);
    }
    let (edit, edit_reason) = if c.read_only {
        (None, Some("Hanya baca: koneksi dalam mode Hanya-Baca (Read-Only).".into()))
    } else {
        match crate::grid::table_edit_info(conn, &req.db_name, &req.table, &col_infos) {
            Ok(info) => (Some(info), None),
            Err(why) => (None, Some(why)),
        }
    };
    let sort_dir = if req.sort_col.trim().is_empty() {
        String::new()
    } else if req.sort_dir.eq_ignore_ascii_case("DESC") {
        "DESC".into()
    } else {
        "ASC".into()
    };
    Ok(DataPage {
        columns: cols,
        rows,
        offset: req.offset,
        limit,
        has_more,
        total_filtered,
        sort_col: req.sort_col.trim().to_string(),
        sort_dir,
        edit,
        edit_reason,
        locked_cells,
    })
}

/// Pratinjau isi tabel dengan sortir & filter opsional (beserta metadata edit bila tersedia).
pub fn table_data_query(req: &TableDataReq) -> Result<DataPage, String> {
    let c = store::get(&req.conn_id)?;
    if let Some(sess) = req.tx_session.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return crate::query::with_open_tx(sess, &req.conn_id, |sc| match sc {
            crate::query::SessionConn::MySql(conn) => table_data_mysql(conn, &c, req),
            crate::query::SessionConn::Postgres(client) => crate::driver::pg::table_data_on_client(client, &c, req),
            crate::query::SessionConn::Sqlite(conn) => crate::driver::sqlite::table_data_on_conn(conn, &c, req),
        });
    }
    if !c.is_mysql_family() {
        return crate::driver::table_data_query(&c, req);
    }
    let mut conn = db::pooled(&c)?;
    table_data_mysql(&mut conn, &c, req)
}

/// Pratinjau isi tabel (wrapper kompatibel).
pub fn table_data(conn_id: &str, db_name: &str, table: &str, offset: u64, limit: u64) -> Result<DataPage, String> {
    table_data_query(&TableDataReq {
        conn_id: conn_id.into(),
        db_name: db_name.into(),
        table: table.into(),
        offset,
        limit,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, class: &str) -> db::ColInfo {
        db::ColInfo {
            name: name.into(),
            col_type: String::new(),
            data_type: String::new(),
            nullable: true,
            key: String::new(),
            default: None,
            extra: String::new(),
            max_len: None,
            class: class.into(),
        }
    }

    #[test]
    fn data_tab_truncates_large_columns_on_server() {
        assert_eq!(mysql_data_select_expr(&info("isi", "str")), "LEFT(`isi`, 20001) AS `isi`");
        assert_eq!(mysql_data_select_expr(&info("doc", "json")), "LEFT(`doc`, 20001) AS `doc`");
        assert_eq!(mysql_data_select_expr(&info("foto", "bin")), "LEFT(`foto`, 20001) AS `foto`");
        assert_eq!(mysql_data_select_expr(&info("id", "num")), "`id`");
        assert_eq!(mysql_data_select_expr(&info("tgl", "date")), "`tgl`");
    }

    #[test]
    fn data_tab_cells_lock_incomplete_values() {
        let full = "a".repeat(DATA_CELL_MAX);
        let (s, ok) = mysql_data_cell(&mysql::Value::Bytes(full.clone().into_bytes()), false);
        assert!(ok);
        assert_eq!(s.as_deref(), Some(full.as_str()));

        let cut = "é".repeat(DATA_CELL_MAX + 1);
        let (s, ok) = mysql_data_cell(&mysql::Value::Bytes(cut.into_bytes()), false);
        assert!(!ok, "nilai terpotong tidak boleh bisa diedit");
        assert!(s.unwrap().ends_with("(lebih dari 20000 karakter)"));

        let (s, ok) = mysql_data_cell(&mysql::Value::Bytes(b"teks biasa".to_vec()), true);
        assert!(!ok, "kolom biner selalu terkunci walau isinya UTF-8");
        assert_eq!(s.as_deref(), Some("0x74656B73206269617361"));

        let (s, ok) = mysql_data_cell(&mysql::Value::Bytes(vec![0xff; DATA_CELL_MAX + 1]), true);
        assert!(!ok);
        assert!(s.unwrap().ends_with("(lebih dari 20000 byte)"));

        assert_eq!(mysql_data_cell(&mysql::Value::NULL, false), (None, true));
    }

    fn col(name: &str, t: &str, len: &str) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            original: Some(name.into()),
            data_type: t.into(),
            length: len.into(),
            nullable: true,
            default_kind: "null".into(),
            ..Default::default()
        }
    }

    fn table() -> TableDesign {
        let mut id = col("id", "BIGINT", "");
        id.unsigned = true;
        id.nullable = false;
        id.default_kind = "none".into();
        id.auto_increment = true;
        TableDesign {
            name: "pelanggan".into(),
            original: Some("pelanggan".into()),
            engine: "InnoDB".into(),
            collation: "utf8mb4_unicode_ci".into(),
            comment: String::new(),
            columns: vec![id, col("nama", "VARCHAR", "100"), col("email", "VARCHAR", "150")],
            indexes: vec![IndexDef {
                name: "PRIMARY".into(),
                original: Some("PRIMARY".into()),
                kind: "PRIMARY".into(),
                columns: vec!["id".into()],
                constraint: false,
                ..Default::default()
            }],
            fks: vec![],
            index_concurrently: false,
        }
    }

    #[test]
    fn create_table_sql() {
        let mut t = table();
        t.original = None;
        for c in &mut t.columns {
            c.original = None;
        }
        t.columns[1].nullable = false;
        t.columns[1].default_kind = "value".into();
        t.columns[1].default_value = "O'Brien".into();
        let p = plan_create("app", &t).unwrap();
        assert_eq!(
            p.statements[0],
            "CREATE TABLE `app`.`pelanggan` (\n  `id` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT,\n  `nama` VARCHAR(100) NOT NULL DEFAULT 'O''Brien',\n  `email` VARCHAR(150) NULL DEFAULT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB DEFAULT COLLATE=utf8mb4_unicode_ci"
        );
    }

    #[test]
    fn no_changes_no_sql() {
        let p = plan_alter("app", &table(), &table()).unwrap();
        assert!(p.statements.is_empty());
    }

    #[test]
    fn alter_rename_add_drop_move() {
        let old = table();
        let mut new = table();
        new.columns[1].name = "nama_lengkap".into(); // rename
        new.columns.remove(2); // drop email
        new.columns.insert(
            1,
            ColumnDef {
                name: "kode".into(),
                data_type: "CHAR".into(),
                length: "5".into(),
                nullable: true,
                default_kind: "null".into(),
                ..Default::default()
            },
        );
        new.indexes.push(IndexDef {
            name: "uq_kode".into(),
            original: None,
            kind: "UNIQUE".into(),
            columns: vec!["kode".into()],
            constraint: false,
            ..Default::default()
        });
        let p = plan_alter("app", &old, &new).unwrap();
        assert!(p.needs_confirm, "drop column butuh konfirmasi");
        assert_eq!(
            p.statements,
            vec!["ALTER TABLE `app`.`pelanggan`\n  DROP COLUMN `email`,\n  ADD COLUMN `kode` CHAR(5) NULL DEFAULT NULL AFTER `id`,\n  CHANGE COLUMN `nama` `nama_lengkap` VARCHAR(100) NULL DEFAULT NULL,\n  ADD UNIQUE KEY `uq_kode` (`kode`)".to_string()]
        );
    }

    #[test]
    fn rejects_injection_and_bad_input() {
        let mut t = table();
        t.columns[1].data_type = "VARCHAR(10); DROP TABLE x".into();
        assert!(plan_alter("app", &table(), &t).is_err());
        let mut t = table();
        t.columns[1].length = "10); DROP TABLE x; --".into();
        assert!(plan_alter("app", &table(), &t).is_err());
        let mut t = table();
        t.columns[1].default_kind = "expr".into();
        t.columns[1].default_value = "1; DROP TABLE x".into();
        assert!(plan_alter("app", &table(), &t).is_err());
        let mut t = table();
        t.indexes.clear();
        assert!(plan_alter("app", &table(), &t).unwrap_err().contains("AUTO_INCREMENT"));
    }

    #[test]
    fn enum_values_rewritten_safely() {
        assert_eq!(parse_enum_values("'a', 'b''c' ,'d'").unwrap(), vec!["a", "b'c", "d"]);
        assert!(parse_enum_values("'a'); DROP TABLE x; --").is_err());
        let mut c = col("status", "ENUM", "'aktif','non''aktif'");
        c.original = None;
        assert_eq!(render_column(&c, "").unwrap(), "`status` ENUM('aktif','non''aktif') NULL DEFAULT NULL");
    }

    #[test]
    fn default_parsing() {
        assert_eq!(parse_default(Some("'it''s'".into()), false, true), ("value".into(), "it's".into()));
        assert_eq!(parse_default(Some("current_timestamp()".into()), false, true), ("expr".into(), "current_timestamp()".into()));
        assert_eq!(parse_default(Some("NULL".into()), true, true), ("null".into(), String::new()));
        assert_eq!(parse_default(None, true, false), ("null".into(), String::new()));
        assert_eq!(parse_default(Some("0".into()), false, false), ("value".into(), "0".into()));
    }

    #[test]
    fn data_grid_clauses_safe_and_valid() {
        let cols = vec![
            db::ColInfo {
                name: "id".into(),
                col_type: "bigint".into(),
                data_type: "bigint".into(),
                nullable: false,
                key: "PRI".into(),
                default: None,
                extra: String::new(),
                max_len: None,
                class: "num".into(),
            },
            db::ColInfo {
                name: "nama".into(),
                col_type: "varchar(100)".into(),
                data_type: "varchar".into(),
                nullable: true,
                key: String::new(),
                default: None,
                extra: String::new(),
                max_len: Some(100),
                class: "str".into(),
            },
            db::ColInfo {
                name: "foto".into(),
                col_type: "longblob".into(),
                data_type: "longblob".into(),
                nullable: true,
                key: String::new(),
                default: None,
                extra: String::new(),
                max_len: None,
                class: "bin".into(),
            },
        ];

        let (w, o) = build_data_clauses(
            &cols,
            &TableDataReq {
                sort_col: "id".into(),
                sort_dir: "desc".into(),
                filter_op: "contains".into(),
                filter_val: "o'bri".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(o, " ORDER BY `id` DESC");
        assert!(w.contains("`id`"));
        assert!(w.contains("`nama`"));
        assert!(!w.contains("`foto`"), "kolom biner dilewati saat cari semua kolom");
        assert!(w.contains("'o''bri'"));

        let (w2, _) =
            build_data_clauses(&cols, &TableDataReq { filter_col: "nama".into(), filter_op: "is_null".into(), ..Default::default() })
                .unwrap();
        assert_eq!(w2, " WHERE `nama` IS NULL");

        assert!(build_data_clauses(&cols, &TableDataReq { sort_col: "id; DROP TABLE x".into(), ..Default::default() }).is_err());
        assert!(build_data_clauses(
            &cols,
            &TableDataReq { filter_col: String::new(), filter_op: "eq".into(), filter_val: "1".into(), ..Default::default() }
        )
        .is_err());
    }
}
