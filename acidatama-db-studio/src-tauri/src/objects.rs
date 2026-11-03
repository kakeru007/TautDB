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
    if name != confirm {
        return Err(format!("Konfirmasi tidak cocok: ketik '{name}' persis untuk melanjutkan."));
    }
    let c = store::get(conn_id)?;
    let mut conn = db::pooled(&c)?;
    let sql = format!("DROP {kind} {}", db::fq(db_name, name));
    conn.query_drop(&sql).map_err(db::err)?;
    Ok(sql)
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
}
