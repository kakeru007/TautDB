//! View, Function, dan Procedure: daftar, lihat definisi, simpan (CREATE OR REPLACE), hapus.
//!
//! Menyimpan memakai `CREATE OR REPLACE` (MariaDB 10.1.3+): bila definisi baru salah, server menolak
//! dan objek lama tetap utuh. Untuk MySQL (tanpa OR REPLACE pada routine) objek dibuat dengan nama
//! sementara dulu untuk validasi, baru kemudian objek lama diganti.

use crate::db::{self, q, row_strings};
use crate::store;
use mysql::prelude::*;
use mysql::Row;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
pub struct ObjectInfo {
    pub name: String,
    /// "VIEW" | "FUNCTION" | "PROCEDURE"
    pub kind: String,
    pub detail: String,
    pub definer: String,
    pub modified: String,
    pub comment: String,
}

pub fn list(conn_id: &str, db_name: &str) -> Result<Vec<ObjectInfo>, String> {
    let c = store::get(conn_id)?;
    if !c.is_mysql_family() {
        return crate::driver::objects_list(&c, db_name);
    }
    let mut conn = db::pooled(&c)?;
    let mut out = Vec::new();
    let views: Vec<Row> = conn
        .exec(
            "SELECT TABLE_NAME, IFNULL(DEFINER,''), IFNULL(SECURITY_TYPE,''), IFNULL(IS_UPDATABLE,'') \
             FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
            (db_name,),
        )
        .map_err(db::err)?;
    for r in &views {
        let s = row_strings(r);
        out.push(ObjectInfo {
            name: s[0].clone().unwrap_or_default(),
            kind: "VIEW".into(),
            detail: format!(
                "SQL SECURITY {}{}",
                s[2].clone().unwrap_or_default(),
                if s[3].as_deref() == Some("YES") { " · bisa di-update" } else { "" }
            ),
            definer: s[1].clone().unwrap_or_default(),
            modified: String::new(),
            comment: String::new(),
        });
    }
    let routines: Vec<Row> = conn
        .exec(
            "SELECT ROUTINE_NAME, ROUTINE_TYPE, IFNULL(DTD_IDENTIFIER,''), IFNULL(DEFINER,''), \
             IFNULL(CAST(LAST_ALTERED AS CHAR),''), IFNULL(ROUTINE_COMMENT,'') \
             FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_TYPE, ROUTINE_NAME",
            (db_name,),
        )
        .map_err(db::err)?;
    for r in &routines {
        let s = row_strings(r);
        let kind = s[1].clone().unwrap_or_default();
        out.push(ObjectInfo {
            name: s[0].clone().unwrap_or_default(),
            detail: if kind == "FUNCTION" { format!("RETURNS {}", s[2].clone().unwrap_or_default()) } else { String::new() },
            kind,
            definer: s[3].clone().unwrap_or_default(),
            modified: s[4].clone().unwrap_or_default(),
            comment: s[5].clone().unwrap_or_default(),
        });
    }
    Ok(out)
}

fn check_kind(kind: &str) -> Result<&'static str, String> {
    match kind.to_uppercase().as_str() {
        "VIEW" => Ok("VIEW"),
        "FUNCTION" => Ok("FUNCTION"),
        "PROCEDURE" => Ok("PROCEDURE"),
        k => Err(format!("Jenis objek '{k}' tidak didukung.")),
    }
}

pub fn ddl(conn_id: &str, db_name: &str, kind: &str, name: &str) -> Result<String, String> {
    let kind = check_kind(kind)?;
    let c = store::get(conn_id)?;
    if !c.is_mysql_family() {
        return crate::driver::object_ddl(&c, db_name, kind, name);
    }
    let mut conn = db::pooled(&c)?;
    let r: Option<Row> = conn.query_first(format!("SHOW CREATE {kind} {}", db::fq(db_name, name))).map_err(db::err)?;
    let s = row_strings(&r.ok_or("Objek tidak ditemukan.")?);
    // SHOW CREATE VIEW: kolom ke-2; SHOW CREATE FUNCTION/PROCEDURE: kolom ke-3 (NULL bila tidak punya hak).
    let idx = if kind == "VIEW" { 1 } else { 2 };
    s.get(idx)
        .cloned()
        .flatten()
        .ok_or_else(|| "Definisi tidak bisa dibaca — user butuh hak SELECT pada mysql.proc atau menjadi pemilik (DEFINER) objek.".into())
}

/// Token kata kunci di header (sebelum nama objek), dengan posisi byte. Berhenti setelah VIEW/FUNCTION/PROCEDURE.
pub struct Header {
    pub kind: String,
    pub name: String,
    /// Posisi byte awal & akhir nama objek (termasuk backtick/`db.`).
    pub name_span: (usize, usize),
    pub has_or_replace: bool,
    pub create_at: usize,
    pub definer_span: Option<(usize, usize)>,
}

fn parse_header(sql: &str) -> Result<Header, String> {
    let body = crate::query::strip_leading_comments(sql);
    let base = sql.len() - body.len();
    let b = body.as_bytes();
    let mut i = 0;
    let mut tokens: Vec<(usize, usize)> = Vec::new();
    let mut definer_span = None;
    let mut kind = String::new();
    while i < b.len() {
        while i < b.len() && (b[i] as char).is_whitespace() {
            i += 1;
        }
        let start = i;
        // Satu token: kata, atau nilai DEFINER (user@host dengan kutip/backtick).
        while i < b.len() && !(b[i] as char).is_whitespace() && b[i] != b'(' {
            let ch = b[i];
            if ch == b'`' || ch == b'\'' || ch == b'"' {
                i += 1;
                while i < b.len() && b[i] != ch {
                    i += 1;
                }
            }
            i += 1;
        }
        if start == i {
            break;
        }
        let tok = &body[start..i];
        let up = tok.to_uppercase();
        if tokens.is_empty() && up != "CREATE" {
            return Err("Definisi harus diawali CREATE (… VIEW / FUNCTION / PROCEDURE).".into());
        }
        let next_is_eq = body[i..].trim_start().starts_with('=');
        if up.starts_with("DEFINER=") || (up == "DEFINER" && next_is_eq) {
            // "DEFINER=`u`@`h`" atau "DEFINER = `u`@`h`"
            let mut end = i;
            if up == "DEFINER" || up == "DEFINER=" {
                let mut j = i;
                for _ in 0..2 {
                    while j < b.len() && (b[j] as char).is_whitespace() {
                        j += 1;
                    }
                    let s = j;
                    while j < b.len() && !(b[j] as char).is_whitespace() {
                        let ch = b[j];
                        if ch == b'`' || ch == b'\'' || ch == b'"' {
                            j += 1;
                            while j < b.len() && b[j] != ch {
                                j += 1;
                            }
                        }
                        j += 1;
                    }
                    if &body[s..j] != "=" {
                        end = j;
                        break;
                    }
                    end = j;
                }
                i = end;
            }
            definer_span = Some((base + start, base + end));
            continue;
        }
        tokens.push((start, i));
        if matches!(up.as_str(), "VIEW" | "FUNCTION" | "PROCEDURE") {
            kind = up;
            break;
        }
        if tokens.len() > 12 {
            break;
        }
    }
    if kind.is_empty() {
        return Err("Tidak menemukan kata kunci VIEW / FUNCTION / PROCEDURE di awal definisi.".into());
    }
    // Nama objek setelah kata kunci jenis (lewati IF NOT EXISTS).
    let mut j = i;
    loop {
        while j < b.len() && (b[j] as char).is_whitespace() {
            j += 1;
        }
        let rest = body[j..].to_uppercase();
        if rest.starts_with("IF NOT EXISTS") {
            j += 13;
            continue;
        }
        break;
    }
    let ns = j;
    while j < b.len() && !(b[j] as char).is_whitespace() && b[j] != b'(' {
        let ch = b[j];
        if ch == b'`' {
            j += 1;
            while j < b.len() && b[j] != b'`' {
                j += 1;
            }
        }
        j += 1;
    }
    let raw = &body[ns..j];
    if raw.is_empty() {
        return Err("Nama objek tidak ditemukan.".into());
    }
    let name = raw.rsplit('.').next().unwrap_or(raw).trim_matches('`').replace("``", "`");
    let words: Vec<String> = tokens.iter().map(|(s, e)| body[*s..*e].to_uppercase()).collect();
    Ok(Header {
        has_or_replace: words.windows(2).any(|w| w[0] == "OR" && w[1] == "REPLACE"),
        kind,
        name,
        name_span: (base + ns, base + j),
        create_at: base + tokens[0].0,
        definer_span,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveSpec {
    pub conn_id: String,
    pub db: String,
    pub kind: String,
    /// Nama objek di server (kosong = objek baru).
    #[serde(default)]
    pub original: String,
    pub sql: String,
    #[serde(default)]
    pub strip_definer: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SaveResult {
    pub name: String,
    pub executed: Vec<String>,
    pub message: String,
}

/// Siapkan SQL final (dipisah agar bisa diuji tanpa server).
pub fn prepare_sql(spec: &SaveSpec, mariadb: bool) -> Result<(String, Header), String> {
    let kind = check_kind(&spec.kind)?;
    let mut sql = spec.sql.trim().to_string();
    while sql.ends_with(';') || sql.ends_with("$$") || sql.ends_with("//") {
        sql = sql.trim_end_matches(';').trim_end_matches("$$").trim_end_matches("//").trim_end().to_string();
    }
    let h = parse_header(&sql)?;
    if h.kind != kind {
        return Err(format!("Definisi berisi {} padahal yang diedit adalah {kind}.", h.kind));
    }
    let lower = sql.to_lowercase();
    let after = &lower[h.name_span.1..];
    // Satu objek per simpan: tolak statement tambahan setelah definisi view.
    if kind == "VIEW" && crate::query::split_sql(&sql).len() > 1 {
        return Err("Hanya satu definisi VIEW per penyimpanan (hapus statement lain setelah ';').".into());
    }
    if kind != "VIEW" && !after.contains("begin") && after.contains(';') && crate::query::split_sql(&sql).len() > 1 {
        return Err("Badan routine dengan beberapa statement harus diapit BEGIN … END.".into());
    }
    // Susun ulang header: hapus DEFINER bila diminta, tambahkan OR REPLACE.
    let mut out = sql.clone();
    if spec.strip_definer {
        if let Some((s, e)) = h.definer_span {
            out.replace_range(s..e, "");
        }
    }
    let h2 = parse_header(&out)?;
    if mariadb && !h2.has_or_replace {
        out.insert_str(h2.create_at + "CREATE".len(), " OR REPLACE");
    }
    let h3 = parse_header(&out)?;
    Ok((out, h3))
}

pub fn save(spec: &SaveSpec) -> Result<SaveResult, String> {
    let c = store::get(&spec.conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        return crate::objects_pg::save(&c, spec, check_kind(&spec.kind)?);
    }
    crate::driver::require_mysql_family(&c, "Editor View/Routine")?;
    let mut conn = db::pooled(&c)?;
    let info = db::server_info(&mut conn)?;
    let mariadb_or_replace = info.is_mariadb && (info.major, info.minor, info.patch) >= (10, 1, 3);
    let kind = check_kind(&spec.kind)?;
    let views_or = kind == "VIEW"; // CREATE OR REPLACE VIEW didukung semua versi
    let (sql, h) = prepare_sql(spec, mariadb_or_replace || views_or)?;
    let mut executed = Vec::new();

    conn.query_drop(format!("USE {}", q(&spec.db))).map_err(db::err)?;
    db::enforce_strict(&mut conn)?;
    let renamed = !spec.original.is_empty() && spec.original != h.name;

    if renamed {
        // Pastikan nama baru belum dipakai agar OR REPLACE tidak menimpa objek lain.
        let exists: Option<u8> = conn
            .exec_first(
                if kind == "VIEW" {
                    "SELECT 1 FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?"
                } else {
                    "SELECT 1 FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA=? AND ROUTINE_NAME=?"
                },
                (&spec.db, &h.name),
            )
            .map_err(db::err)?;
        if exists.is_some() {
            return Err(format!("Sudah ada objek bernama '{}' — pilih nama lain.", h.name));
        }
    }

    if mariadb_or_replace || views_or {
        conn.query_drop(&sql).map_err(|e| format!("Server menolak definisi (objek lama tidak berubah): {e}"))?;
        executed.push(sql.clone());
    } else {
        // MySQL: validasi dengan membuat salinan bernama sementara, lalu ganti.
        let tmp = format!("{}__ads_tmp", h.name);
        let tmp_sql = format!("{}{}{}", &sql[..h.name_span.0], q(&tmp), &sql[h.name_span.1..]);
        conn.query_drop(&tmp_sql).map_err(|e| format!("Server menolak definisi (objek lama tidak berubah): {e}"))?;
        conn.query_drop(format!("DROP {kind} {}", q(&tmp))).map_err(db::err)?;
        if spec.original == h.name {
            conn.query_drop(format!("DROP {kind} IF EXISTS {}", q(&h.name))).map_err(db::err)?;
        }
        conn.query_drop(&sql).map_err(db::err)?;
        executed.push(sql.clone());
    }
    if renamed {
        let drop = format!("DROP {kind} IF EXISTS {}", q(&spec.original));
        conn.query_drop(&drop).map_err(|e| format!("{} '{}' dibuat, tetapi objek lama gagal dihapus: {e}", kind, h.name))?;
        executed.push(drop);
    }
    Ok(SaveResult {
        message: if spec.original.is_empty() {
            format!("{kind} {} dibuat.", h.name)
        } else if renamed {
            format!("{kind} {} diganti nama menjadi {}.", spec.original, h.name)
        } else {
            format!("{kind} {} diperbarui.", h.name)
        },
        name: h.name,
        executed,
    })
}

pub fn drop(conn_id: &str, db_name: &str, kind: &str, name: &str, confirm: &str) -> Result<String, String> {
    let kind = check_kind(kind)?;
    let c = store::get(conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        return crate::objects_pg::drop(&c, db_name, kind, name, confirm);
    }
    if name != confirm {
        return Err(format!("Konfirmasi tidak cocok: ketik '{name}' persis untuk melanjutkan."));
    }
    crate::driver::require_mysql_family(&c, "Hapus View/Routine")?;
    let mut conn = db::pooled(&c)?;
    let sql = format!("DROP {kind} {}", db::fq(db_name, name));
    conn.query_drop(&sql).map_err(db::err)?;
    Ok(sql)
}

// --------------------------------------------------------------------------
// Jalankan & pratinjau Function / Procedure
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Param {
    pub pos: u32,
    /// "IN" | "OUT" | "INOUT" (function: selalu "IN")
    pub mode: String,
    pub name: String,
    pub dtype: String,
}

/// Parameter routine dari information_schema.PARAMETERS (posisi 0 = nilai kembali function, dilewati).
pub fn params(conn_id: &str, db_name: &str, kind: &str, name: &str) -> Result<Vec<Param>, String> {
    let kind = check_routine(kind)?;
    let c = store::get(conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        return crate::objects_pg::params(&c, db_name, kind, name);
    }
    crate::driver::require_mysql_family(&c, "Parameter Routine")?;
    let mut conn = db::pooled(&c)?;
    read_params(&mut conn, db_name, kind, name)
}

fn read_params(conn: &mut impl Queryable, db_name: &str, kind: &str, name: &str) -> Result<Vec<Param>, String> {
    let rows: Vec<Row> = conn
        .exec(
            "SELECT ORDINAL_POSITION, IFNULL(PARAMETER_MODE,''), IFNULL(PARAMETER_NAME,''), IFNULL(DTD_IDENTIFIER,'') \
             FROM information_schema.PARAMETERS \
             WHERE SPECIFIC_SCHEMA = ? AND SPECIFIC_NAME = ? AND ROUTINE_TYPE = ? AND ORDINAL_POSITION > 0 \
             ORDER BY ORDINAL_POSITION",
            (db_name, name, kind),
        )
        .map_err(db::err)?;
    Ok(rows
        .iter()
        .map(|r| {
            let s = row_strings(r);
            let mode = s[1].clone().unwrap_or_default().to_uppercase();
            Param {
                pos: s[0].as_deref().and_then(|x| x.parse().ok()).unwrap_or(0),
                mode: if mode.is_empty() { "IN".into() } else { mode },
                name: s[2].clone().unwrap_or_default(),
                dtype: s[3].clone().unwrap_or_default(),
            }
        })
        .collect())
}

fn check_routine(kind: &str) -> Result<&'static str, String> {
    match check_kind(kind)? {
        "VIEW" => Err("View tidak dijalankan — buka tab Data untuk melihat isinya.".into()),
        k => Ok(k),
    }
}

/// Variabel user untuk parameter OUT/INOUT ke-`pos`.
fn out_var(pos: u32) -> String {
    format!("@__ads_p{pos}")
}

/// Susun statement pemanggilan: (statement sebelum CALL, statement utama, SELECT nilai OUT/INOUT).
/// Nilai argumen selalu dikirim sebagai literal string (atau NULL) — bukan ekspresi SQL — sehingga
/// hasilnya tepat satu statement pemanggilan dan tidak bisa disisipi statement lain.
pub fn build_call(
    db_name: &str,
    kind: &str,
    name: &str,
    params: &[Param],
    args: &[Option<String>],
) -> Result<(Vec<String>, String, Option<String>), String> {
    let kind = check_routine(kind)?;
    if args.len() != params.len() {
        return Err(format!(
            "Jumlah argumen ({}) tidak sama dengan jumlah parameter ({}). Muat ulang daftar parameter.",
            args.len(),
            params.len()
        ));
    }
    let val = |a: &Option<String>| a.as_deref().map(db::lit).unwrap_or_else(|| "NULL".into());
    let target = db::fq(db_name, name);
    if kind == "FUNCTION" {
        let list: Vec<String> = args.iter().map(val).collect();
        return Ok((Vec::new(), format!("SELECT {target}({}) AS {}", list.join(", "), q(name)), None));
    }
    let mut pre = Vec::new();
    let mut list = Vec::new();
    let mut outs = Vec::new();
    for (p, a) in params.iter().zip(args) {
        match p.mode.as_str() {
            "OUT" | "INOUT" => {
                let v = out_var(p.pos);
                // OUT pun di-reset agar tidak menampilkan sisa nilai lama.
                pre.push(format!("SET {v} = {}", if p.mode == "INOUT" { val(a) } else { "NULL".into() }));
                outs.push(format!("{v} AS {}", q(if p.name.is_empty() { "out" } else { &p.name })));
                list.push(v);
            }
            _ => list.push(val(a)),
        }
    }
    let after = if outs.is_empty() { None } else { Some(format!("SELECT {}", outs.join(", "))) };
    Ok((pre, format!("CALL {target}({})", list.join(", ")), after))
}

/// Token huruf/angka (huruf besar) dari SELURUH teks — termasuk isi string & komentar, agar SQL dinamis
/// (`PREPARE s FROM '…'`) ikut terperiksa.
fn raw_tokens(def: &str) -> Vec<String> {
    def.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|t| !t.is_empty()).map(|t| t.to_uppercase()).collect()
}

/// Alasan routine tidak boleh dijalankan di mode "Baca saja": perintah yang bisa mengubah sesi
/// menjadi READ WRITE (setelah COMMIT di dalam procedure) dan dengan begitu lolos dari proteksi.
pub fn read_only_violation(def: &str) -> Option<String> {
    let t = raw_tokens(def);
    if let Some(x) = t.iter().find(|x| matches!(x.as_str(), "TX_READ_ONLY" | "TRANSACTION_READ_ONLY")) {
        return Some(format!("mengubah variabel {}", x.to_lowercase()));
    }
    if t.windows(2).any(|w| w[0] == "READ" && w[1] == "WRITE") {
        return Some("berisi READ WRITE (mengubah mode transaksi)".into());
    }
    None
}

/// Procedure yang dipanggil (CALL) di dalam definisi — termasuk di dalam string SQL dinamis.
pub fn called_procs(def: &str) -> Vec<(Option<String>, String)> {
    let b = def.as_bytes();
    let up = def.to_uppercase();
    let ub = up.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(off) = up[i..].find("CALL") {
        let at = i + off;
        i = at + 4;
        let before_ok = at == 0 || !(ub[at - 1].is_ascii_alphanumeric() || ub[at - 1] == b'_' || ub[at - 1] == b'`');
        let after_ok = i < ub.len() && (ub[i] as char).is_whitespace();
        if !before_ok || !after_ok {
            continue;
        }
        let mut j = i;
        while j < b.len() && (b[j] as char).is_whitespace() {
            j += 1;
        }
        // Nama: segmen `ber backtick` atau kata, dipisah titik.
        let mut parts = Vec::new();
        loop {
            let mut part = String::new();
            if j < b.len() && b[j] == b'`' {
                j += 1;
                while j < b.len() {
                    if b[j] == b'`' {
                        if b.get(j + 1) == Some(&b'`') {
                            part.push('`');
                            j += 2;
                            continue;
                        }
                        j += 1;
                        break;
                    }
                    let ch = def[j..].chars().next().unwrap();
                    part.push(ch);
                    j += ch.len_utf8();
                }
            } else {
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'$' || b[j] >= 0x80) {
                    let ch = def[j..].chars().next().unwrap();
                    part.push(ch);
                    j += ch.len_utf8();
                }
            }
            if part.is_empty() {
                break;
            }
            parts.push(part);
            if j < b.len() && b[j] == b'.' {
                j += 1;
                continue;
            }
            break;
        }
        match parts.len() {
            1 => out.push((None, parts.remove(0))),
            2 => {
                let n = parts.pop().unwrap();
                out.push((parts.pop(), n));
            }
            _ => {}
        }
        i = j.max(i);
    }
    out.sort();
    out.dedup();
    out
}

/// Periksa routine (dan procedure yang dipanggilnya, sampai 8 tingkat) untuk mode "Baca saja".
fn check_read_only(conn: &mut impl Queryable, db_name: &str, kind: &str, name: &str) -> Result<(), String> {
    let mut todo = vec![(db_name.to_string(), kind.to_string(), name.to_string(), 0usize)];
    let mut seen = std::collections::HashSet::new();
    while let Some((d, k, n, depth)) = todo.pop() {
        if !seen.insert((d.to_lowercase(), k.clone(), n.to_lowercase())) {
            continue;
        }
        let label = if depth == 0 { format!("{k} {n}") } else { format!("procedure {d}.{n} (dipanggil di dalamnya)") };
        if depth > 8 {
            return Err(format!("Rantai pemanggilan procedure terlalu dalam di {label}."));
        }
        let r: Option<Row> = conn
            .query_first(format!("SHOW CREATE {k} {}", db::fq(&d, &n)))
            .map_err(|e| format!("Definisi {label} tidak bisa diperiksa: {}", db::err(e)))?;
        let def = r.and_then(|r| row_strings(&r).get(2).cloned().flatten()).ok_or_else(|| {
            format!("Definisi {label} tidak bisa dibaca (butuh hak SELECT pada mysql.proc atau menjadi DEFINER), jadi tidak bisa dipastikan aman.")
        })?;
        if let Some(why) = read_only_violation(&def) {
            return Err(format!("{label} {why}."));
        }
        for (cd, cn) in called_procs(&def) {
            todo.push((cd.unwrap_or_else(|| d.clone()), "PROCEDURE".into(), cn, depth + 1));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoutineRunSpec {
    /// Sesi untuk pembatalan (`query_cancel`).
    pub session: String,
    pub conn_id: String,
    pub db: String,
    pub kind: String,
    pub name: String,
    /// Nilai per parameter sesuai urutan; None = NULL. Nilai untuk parameter OUT diabaikan.
    #[serde(default)]
    pub args: Vec<Option<String>>,
    /// "read" (sesi READ ONLY lalu ROLLBACK) | "auto" (auto-commit, wajib `confirmed`)
    pub mode: String,
    #[serde(default)]
    pub max_rows: usize,
    #[serde(default)]
    pub confirmed: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RoutineRunResult {
    /// Semua statement yang (akan) dijalankan, untuk ditampilkan/disalin.
    pub sql: String,
    pub needs_confirm: bool,
    /// Mode "Baca saja" ditolak sebelum menyentuh data (alasan).
    pub blocked: Option<String>,
    pub result: Option<crate::query::StmtResult>,
    /// Nilai parameter OUT/INOUT setelah CALL: (nama, nilai).
    pub outs: Vec<(String, Option<String>)>,
    /// Pesan server (mis. `RAISE NOTICE` di PostgreSQL).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
    pub ms: u128,
}

pub fn run(spec: &RoutineRunSpec) -> Result<RoutineRunResult, String> {
    let kind = check_routine(&spec.kind)?;
    let mode = spec.mode.as_str();
    if !matches!(mode, "read" | "auto") {
        return Err(format!("Mode '{mode}' tidak dikenal."));
    }
    let cfg = store::get(&spec.conn_id)?;
    if cfg.engine_kind() == crate::driver::Engine::Postgres {
        return crate::objects_pg::run(&cfg, spec, kind);
    }
    crate::driver::require_mysql_family(&cfg, "Eksekusi Routine")?;
    let params = {
        let mut pc = db::pooled(&cfg)?;
        read_params(&mut pc, &spec.db, kind, &spec.name)?
    };
    let (pre, call, after) = build_call(&spec.db, kind, &spec.name, &params, &spec.args)?;
    let mut all: Vec<String> = pre.clone();
    all.push(call.clone());
    all.extend(after.clone());
    let mut out = RoutineRunResult { sql: all.join(";\n") + ";", ..Default::default() };
    if mode == "auto" && !spec.confirmed {
        out.needs_confirm = true;
        return Ok(out);
    }

    let _guard = crate::query::claim(&spec.session)?;
    // Koneksi khusus (bukan pool) agar pengaturan sesi READ ONLY tidak terbawa ke pekerjaan lain.
    let mut conn = db::connect(&cfg, Some(&spec.db))?;
    if mode == "read" {
        if let Err(why) = check_read_only(&mut conn, &spec.db, kind, &spec.name) {
            out.blocked = Some(format!(
                "Tidak dijalankan di mode \"Baca saja\": {why}\n\nPeriksa definisinya, lalu jalankan dengan mode \"Auto-commit\" bila memang ingin menjalankannya."
            ));
            return Ok(out);
        }
    }
    db::enforce_strict(&mut conn)?;
    crate::query::track(&spec.session, &cfg, conn.connection_id());
    let max_rows = if spec.max_rows == 0 { 1000 } else { spec.max_rows.min(50_000) };
    let t0 = std::time::Instant::now();
    let res = (|| -> Result<crate::query::StmtResult, String> {
        if mode == "read" {
            // Semua transaksi berikutnya di sesi ini juga READ ONLY: COMMIT di dalam procedure
            // tidak membuka jalan untuk menulis.
            conn.query_drop("SET SESSION TRANSACTION READ ONLY").map_err(db::err)?;
            conn.query_drop("START TRANSACTION READ ONLY").map_err(db::err)?;
        }
        for s in &pre {
            conn.query_drop(s).map_err(db::err)?;
        }
        let mut r = crate::query::StmtResult {
            sql: crate::query::preview(&call),
            kind: if mode == "read" { "read".into() } else { "write".into() },
            full_sql: call.clone(),
            edit_reason: Some("Hanya baca: hasil function/procedure tidak bisa diedit langsung.".into()),
            ..Default::default()
        };
        let st = std::time::Instant::now();
        if let Err(e) = crate::query::exec_one(&mut conn, &call, 0, max_rows, &mut r) {
            r.error = Some(e);
        }
        r.ms = st.elapsed().as_millis();
        if r.error.is_none() {
            if let Some(a) = &after {
                let row: Option<Row> = conn.query_first(a).map_err(db::err)?;
                if let Some(row) = row {
                    let names = row.columns_ref().iter().map(|c| c.name_str().into_owned()).collect::<Vec<_>>();
                    out.outs = names.into_iter().zip(row_strings(&row)).collect();
                }
            }
        }
        Ok(r)
    })();
    if mode == "read" {
        let _ = conn.query_drop("ROLLBACK");
    }
    out.ms = t0.elapsed().as_millis();
    let r = res?;
    crate::query::history_add(crate::query::HistoryItem {
        sql: out.sql.chars().take(20000).collect(),
        conn_id: spec.conn_id.clone(),
        db: spec.db.clone(),
        mode: spec.mode.clone(),
        at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        ok: r.error.is_none(),
        ms: out.ms,
        summary: match &r.error {
            Some(e) => e.lines().next().unwrap_or("").to_string(),
            None => format!("{kind} {}", spec.name),
        },
    });
    out.result = Some(r);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(sql: &str, kind: &str, strip: bool) -> SaveSpec {
        SaveSpec {
            conn_id: String::new(),
            db: "app".into(),
            kind: kind.into(),
            original: String::new(),
            sql: sql.into(),
            strip_definer: strip,
        }
    }

    #[test]
    fn adds_or_replace_and_strips_definer() {
        let s = "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v_aktif` AS select 1 AS `x`;";
        let (out, h) = prepare_sql(&spec(s, "VIEW", true), true).unwrap();
        assert_eq!(out, "CREATE OR REPLACE ALGORITHM=UNDEFINED  SQL SECURITY DEFINER VIEW `v_aktif` AS select 1 AS `x`");
        assert_eq!(h.name, "v_aktif");
        let (out, _) = prepare_sql(&spec(s, "VIEW", false), true).unwrap();
        assert!(out.contains("DEFINER=`root`@`%`"));
    }

    #[test]
    fn routine_header_and_validation() {
        let s = "CREATE DEFINER = 'app'@'localhost' FUNCTION `hitung`(a INT) RETURNS int(11)\nDETERMINISTIC\nBEGIN\n  DECLARE x INT;\n  SET x = a * 2;\n  RETURN x;\nEND$$";
        let (out, h) = prepare_sql(&spec(s, "FUNCTION", true), true).unwrap();
        assert_eq!(h.name, "hitung");
        assert!(out.starts_with("CREATE OR REPLACE  FUNCTION `hitung`(a INT)"), "{out}");
        assert!(out.ends_with("END"));
        assert!(prepare_sql(&spec(s, "PROCEDURE", false), true).is_err(), "jenis tidak cocok harus ditolak");
        assert!(prepare_sql(&spec("DROP VIEW x", "VIEW", false), true).is_err());
        assert!(prepare_sql(&spec("CREATE VIEW v AS SELECT 1; DROP TABLE t", "VIEW", false), true).is_err());
    }

    fn p(pos: u32, mode: &str, name: &str) -> Param {
        Param { pos, mode: mode.into(), name: name.into(), dtype: "int(11)".into() }
    }

    #[test]
    fn build_call_function_and_procedure() {
        let (pre, call, after) =
            build_call("app", "FUNCTION", "f`x", &[p(1, "IN", "a"), p(2, "IN", "b")], &[Some("O'Brien\\".into()), None]).unwrap();
        assert!(pre.is_empty() && after.is_none());
        assert_eq!(call, "SELECT `app`.`f``x`('O''Brien\\\\', NULL) AS `f``x`");

        let ps = [p(1, "IN", "a"), p(2, "OUT", "b"), p(3, "INOUT", "c")];
        let (pre, call, after) =
            build_call("app", "PROCEDURE", "sp", &ps, &[Some("5".into()), Some("diabaikan".into()), Some("x".into())]).unwrap();
        assert_eq!(pre, vec!["SET @__ads_p2 = NULL", "SET @__ads_p3 = 'x'"]);
        assert_eq!(call, "CALL `app`.`sp`('5', @__ads_p2, @__ads_p3)");
        assert_eq!(after.as_deref(), Some("SELECT @__ads_p2 AS `b`, @__ads_p3 AS `c`"));
        // Nilai berisi statement lain tetap menjadi literal.
        let (_, call, _) = build_call("app", "PROCEDURE", "sp", &[p(1, "IN", "a")], &[Some("1'); DROP TABLE t; --".into())]).unwrap();
        assert_eq!(crate::query::split_sql(&call).len(), 1, "{call}");
        assert!(build_call("app", "PROCEDURE", "sp", &ps, &[None]).is_err(), "jumlah argumen salah");
        assert!(build_call("app", "VIEW", "v", &[], &[]).is_err());
    }

    #[test]
    fn read_only_scan() {
        assert!(read_only_violation("CREATE PROCEDURE p() BEGIN SELECT * FROM t WHERE note = 'read'; END").is_none());
        assert!(read_only_violation("BEGIN COMMIT; SET SESSION TRANSACTION READ WRITE; INSERT INTO t VALUES (1); END").is_some());
        assert!(read_only_violation("BEGIN COMMIT; SET SESSION tx_read_only = 0; END").is_some());
        assert!(read_only_violation("BEGIN SET @s = 'SET @@transaction_read_only=0'; PREPARE x FROM @s; END").is_some(), "SQL dinamis");
        assert_eq!(
            called_procs("BEGIN CALL sub(1); call `lain`.`p``2`(); SET @s='CALL dyn()'; -- recall x\n SELECT 1 AS `call`; END"),
            vec![(None, "dyn".to_string()), (None, "sub".to_string()), (Some("lain".to_string()), "p`2".to_string())]
        );
    }
}
