//! Salin objek program (view, function, procedure, trigger, event) dari database sumber ke tujuan.
//!
//! Dijalankan SETELAH data tabel selesai disalin & diverifikasi, sehingga trigger tidak ikut
//! menyala (dan mengubah data) saat data dimuat. Sumber hanya dibaca (SHOW CREATE ...).
//! - View dibuat berulang sampai semua dependensi (view yang memakai view lain) terpenuhi.
//! - Routine/trigger/event dibuat dengan sql_mode aslinya agar perilakunya sama.
//! - DEFINER dipertahankan bila user-nya ada di server tujuan; bila tidak ada / tidak punya hak,
//!   DEFINER dilepas (objek dimiliki user koneksi) dan dicatat sebagai peringatan.
//! - Event dibuat dalam keadaan DISABLE agar tidak berjalan ganda dengan server lama;
//!   aktifkan setelah aplikasi dipindah ke server baru.

use crate::clone::TableResult;
use crate::db::{self, fq, q, row_strings};
use mysql::prelude::*;
use mysql::{Conn, Row};
use std::collections::{HashMap, HashSet};

/// Lepas klausa `DEFINER=...` dari header CREATE (view/routine/trigger/event).
pub fn strip_definer(sql: &str) -> String {
    let up = sql.to_uppercase();
    // Hanya di header (sebelum kata kunci jenis objek), agar teks di badan objek tidak tersentuh.
    let header_end =
        [" VIEW ", " FUNCTION ", " PROCEDURE ", " TRIGGER ", " EVENT "].iter().filter_map(|k| up.find(k)).min().unwrap_or(up.len());
    // Cari "DEFINER" sebagai kata utuh yang diikuti '=' (bukan "SQL SECURITY DEFINER").
    let mut from = 0;
    while let Some(rel) = up[from..header_end].find("DEFINER") {
        let s = from + rel;
        let after = up[s + 7..].trim_start();
        let boundary = s == 0 || up.as_bytes()[s - 1].is_ascii_whitespace();
        if boundary && after.starts_with('=') {
            let b = sql.as_bytes();
            let mut j = s + 7;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            j += 1; // '='
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            // nilai: user@host, tiap bagian boleh berkutip; CURRENT_USER / CURRENT_USER() juga mungkin.
            while j < b.len() && !b[j].is_ascii_whitespace() {
                let ch = b[j];
                if ch == b'`' || ch == b'\'' || ch == b'"' {
                    j += 1;
                    while j < b.len() && b[j] != ch {
                        j += 1;
                    }
                }
                j += 1;
            }
            let j = j.min(b.len());
            let mut out = String::with_capacity(sql.len());
            out.push_str(sql[..s].trim_end());
            out.push(' ');
            out.push_str(sql[j..].trim_start());
            return out;
        }
        from = s + 7;
    }
    sql.to_string()
}

/// DEFINER dalam bentuk `user@host` tanpa kutip, untuk dicocokkan dengan mysql.user.
fn definer_of(sql: &str) -> Option<String> {
    let stripped = strip_definer(sql);
    if stripped == sql {
        return None;
    }
    let up = sql.to_uppercase();
    let s = up.find("DEFINER")?;
    let rest = &sql[s + 7..];
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let end = {
        let b = rest.as_bytes();
        let mut j = 0;
        while j < b.len() && !b[j].is_ascii_whitespace() {
            let ch = b[j];
            if ch == b'`' || ch == b'\'' || ch == b'"' {
                j += 1;
                while j < b.len() && b[j] != ch {
                    j += 1;
                }
            }
            j += 1;
        }
        j.min(b.len())
    };
    Some(rest[..end].replace(['`', '\'', '"'], ""))
}

/// Ganti rujukan `db_sumber`. menjadi `db_tujuan`. (SHOW CREATE VIEW selalu menulis nama database).
pub fn retarget_db(sql: &str, src_db: &str, tgt_db: &str) -> String {
    if src_db == tgt_db {
        return sql.to_string();
    }
    sql.replace(&format!("{}.", q(src_db)), &format!("{}.", q(tgt_db)))
}

/// Event baru selalu DISABLE agar tidak berjalan ganda dengan server lama.
pub fn disable_event(sql: &str) -> String {
    for (from, to) in [("PRESERVE ENABLE ", "PRESERVE DISABLE "), ("PRESERVE DISABLE ON SLAVE ", "PRESERVE DISABLE ")] {
        if let Some(i) = sql.find(from) {
            let mut out = sql.to_string();
            out.replace_range(i..i + from.len(), to);
            return out;
        }
    }
    sql.to_string()
}

fn names(conn: &mut Conn, sql: &str, db: &str) -> Vec<Vec<Option<String>>> {
    conn.exec::<Row, _, _>(sql, (db,)).map(|r| r.iter().map(row_strings).collect()).unwrap_or_default()
}

/// Penggantian nama saat menggabungkan beberapa database ke satu database (fitur Gabung).
pub struct Rename<'a> {
    /// Prefix objek dari database sumber yang sedang disalin.
    pub prefix: &'a str,
    /// Prefix tiap database sumber yang ikut digabung — rujukan `db`.`objek` ke database ini ditulis ulang.
    pub prefixes: &'a HashMap<String, String>,
    /// Nama tabel/view/routine database sumber (huruf kecil) untuk mendeteksi rujukan tanpa kualifikasi.
    pub local_names: &'a HashSet<String>,
}

pub(crate) struct Obj {
    pub(crate) kind: &'static str,
    pub(crate) name: String,
    pub(crate) sql: String,
    pub(crate) sql_mode: Option<String>,
    pub(crate) time_zone: Option<String>,
    /// `db`.`nama` asal bila nama tujuan berbeda.
    pub(crate) source: String,
    /// Catatan dari penggantian nama (mis. rujukan tabel tanpa prefix di badan objek).
    pub(crate) note: String,
}

impl Obj {
    fn new(kind: &'static str, name: String, sql: String, sql_mode: Option<String>, time_zone: Option<String>) -> Self {
        Obj { kind, name, sql, sql_mode, time_zone, source: String::new(), note: String::new() }
    }
}

fn result(o: &Obj, status: &str, message: impl Into<String>, ddl: &str) -> TableResult {
    TableResult {
        table: o.name.clone(),
        status: status.into(),
        message: message.into(),
        verdict: o.kind.into(),
        ddl: ddl.into(),
        source: o.source.clone(),
        ..Default::default()
    }
}

/// Terapkan prefix ke nama objek & rujukan di definisinya. Gagal bila header tidak dikenali / nama terlalu panjang.
fn apply_rename(o: &mut Obj, rn: &Rename, src_db: &str, tgt_db: &str) -> Result<(), String> {
    let new_name = format!("{}{}", rn.prefix, o.name);
    if new_name.chars().count() > 64 {
        return Err(format!("Nama tujuan `{new_name}` lebih dari 64 karakter."));
    }
    let (sql, body_from) = crate::merge::rename_and_retarget(o.kind, &o.sql, rn.prefix, rn.prefixes, tgt_db)?;
    if o.kind != "VIEW" && !rn.prefix.is_empty() {
        // SHOW CREATE VIEW selalu menulis `db`.`tabel`; badan routine/trigger/event bisa memakai nama polos.
        let refs = crate::merge::unqualified_refs(&sql, body_from, rn.local_names);
        if !refs.is_empty() {
            o.note = format!(
                "Badan objek menyebut nama tanpa prefix ({}) — tidak diubah otomatis; periksa & sesuaikan dengan nama baru ({}…). ",
                refs.join(", "),
                rn.prefix
            );
        }
    }
    o.source = format!("{src_db}.{}", o.name);
    o.name = new_name;
    o.sql = sql;
    Ok(())
}

/// Baca definisi semua objek program di `src_db`. Urutan: view, function, procedure, trigger, event.
pub(crate) fn read_objects(src: &mut Conn, src_db: &str, errors: &mut Vec<TableResult>) -> Vec<Obj> {
    let mut out = Vec::new();
    let mut push_err = |kind: &'static str, name: &str, e: String| {
        errors.push(TableResult {
            table: name.into(),
            status: "gagal".into(),
            message: format!("Definisi tidak bisa dibaca dari sumber: {e}"),
            verdict: kind.into(),
            source: format!("{src_db}.{name}"),
            ..Default::default()
        })
    };

    for r in names(src, "SELECT TABLE_NAME FROM information_schema.VIEWS WHERE TABLE_SCHEMA=? ORDER BY TABLE_NAME", src_db) {
        let name = r[0].clone().unwrap_or_default();
        match src.query_first::<Row, _>(format!("SHOW CREATE VIEW {}", fq(src_db, &name))) {
            Ok(Some(row)) => match row_strings(&row).get(1).cloned().flatten() {
                Some(sql) => out.push(Obj::new("VIEW", name, sql, None, None)),
                None => push_err("VIEW", &name, "definisi kosong (hak akses kurang)".into()),
            },
            Ok(None) => push_err("VIEW", &name, "tidak ditemukan".into()),
            Err(e) => push_err("VIEW", &name, e.to_string()),
        }
    }
    for kind in ["FUNCTION", "PROCEDURE"] {
        let sql = "SELECT ROUTINE_NAME FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA=? AND ROUTINE_TYPE=? ORDER BY ROUTINE_NAME";
        let list: Vec<Vec<Option<String>>> =
            src.exec::<Row, _, _>(sql, (src_db, kind)).map(|r| r.iter().map(row_strings).collect()).unwrap_or_default();
        for r in list {
            let name = r[0].clone().unwrap_or_default();
            match src.query_first::<Row, _>(format!("SHOW CREATE {kind} {}", fq(src_db, &name))) {
                Ok(Some(row)) => {
                    let s = row_strings(&row);
                    match s.get(2).cloned().flatten() {
                        Some(def) => out.push(Obj::new(
                            if kind == "FUNCTION" { "FUNCTION" } else { "PROCEDURE" },
                            name,
                            def,
                            s.get(1).cloned().flatten(),
                            None,
                        )),
                        None => push_err(
                            if kind == "FUNCTION" { "FUNCTION" } else { "PROCEDURE" },
                            &name,
                            "definisi kosong — user butuh hak SELECT pada mysql.proc".into(),
                        ),
                    }
                }
                Ok(None) => {}
                Err(e) => push_err(if kind == "FUNCTION" { "FUNCTION" } else { "PROCEDURE" }, &name, e.to_string()),
            }
        }
    }
    // Trigger: pertahankan urutan eksekusi (ACTION_ORDER ada sejak MariaDB 10.2; 10.1 cukup per tabel).
    let mut trg = names(
        src,
        "SELECT TRIGGER_NAME FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA=? ORDER BY EVENT_OBJECT_TABLE, ACTION_TIMING, EVENT_MANIPULATION, ACTION_ORDER",
        src_db,
    );
    if trg.is_empty() {
        trg = names(
            src,
            "SELECT TRIGGER_NAME FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA=? ORDER BY EVENT_OBJECT_TABLE, TRIGGER_NAME",
            src_db,
        );
    }
    for r in trg {
        let name = r[0].clone().unwrap_or_default();
        match src.query_first::<Row, _>(format!("SHOW CREATE TRIGGER {}", fq(src_db, &name))) {
            Ok(Some(row)) => {
                let s = row_strings(&row);
                match s.get(2).cloned().flatten() {
                    Some(def) => out.push(Obj::new("TRIGGER", name, def, s.get(1).cloned().flatten(), None)),
                    None => push_err("TRIGGER", &name, "definisi kosong".into()),
                }
            }
            Ok(None) => {}
            Err(e) => push_err("TRIGGER", &name, e.to_string()),
        }
    }
    for r in names(src, "SELECT EVENT_NAME FROM information_schema.EVENTS WHERE EVENT_SCHEMA=? ORDER BY EVENT_NAME", src_db) {
        let name = r[0].clone().unwrap_or_default();
        match src.query_first::<Row, _>(format!("SHOW CREATE EVENT {}", fq(src_db, &name))) {
            Ok(Some(row)) => {
                let s = row_strings(&row);
                match s.get(3).cloned().flatten() {
                    Some(def) => out.push(Obj::new("EVENT", name, def, s.get(1).cloned().flatten(), s.get(2).cloned().flatten())),
                    None => push_err("EVENT", &name, "definisi kosong".into()),
                }
            }
            Ok(None) => {}
            Err(e) => push_err("EVENT", &name, e.to_string()),
        }
    }
    out
}

/// Objek yang sudah ada di tujuan (kind, name).
fn existing(tgt: &mut Conn, db: &str) -> HashSet<(String, String)> {
    let mut set = HashSet::new();
    for (kind, sql) in [
        ("VIEW", "SELECT TABLE_NAME FROM information_schema.VIEWS WHERE TABLE_SCHEMA=?"),
        ("ROUTINE", "SELECT CONCAT(ROUTINE_TYPE, ' ', ROUTINE_NAME) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA=?"),
        ("TRIGGER", "SELECT TRIGGER_NAME FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA=?"),
        ("EVENT", "SELECT EVENT_NAME FROM information_schema.EVENTS WHERE EVENT_SCHEMA=?"),
    ] {
        for r in names(tgt, sql, db) {
            if let Some(n) = r[0].clone() {
                match kind {
                    "ROUTINE" => {
                        if let Some((k, name)) = n.split_once(' ') {
                            set.insert((k.to_string(), name.to_string()));
                        }
                    }
                    _ => {
                        set.insert((kind.to_string(), n));
                    }
                }
            }
        }
    }
    set
}

fn exec_with_mode(tgt: &mut Conn, o: &Obj, sql: &str) -> Result<(), String> {
    // Simpan sql_mode sesi (strict) lalu pakai sql_mode asli objek selama CREATE.
    let saved: Option<String> = tgt.query_first("SELECT @@SESSION.sql_mode").map_err(db::err)?;
    if let Some(m) = &o.sql_mode {
        // sql_mode lama bisa memuat opsi yang tidak dikenal versi baru — pakai yang dikenal saja.
        if tgt.exec_drop("SET SESSION sql_mode = ?", (m,)).is_err() {
            let known: Vec<&str> = m.split(',').filter(|x| !x.is_empty()).collect();
            let mut keep = Vec::new();
            for k in known {
                if tgt.exec_drop("SET SESSION sql_mode = ?", (k,)).is_ok() {
                    keep.push(k);
                }
            }
            let _ = tgt.exec_drop("SET SESSION sql_mode = ?", (keep.join(","),));
        }
    }
    if let Some(tz) = &o.time_zone {
        if tz != "SYSTEM" {
            let _ = tgt.exec_drop("SET time_zone = ?", (tz,));
        }
    }
    let r = tgt.query_drop(sql).map_err(db::err);
    let _ = tgt.exec_drop("SET SESSION sql_mode = ?", (saved.unwrap_or_default(),));
    let _ = tgt.query_drop("SET time_zone = '+00:00'");
    r
}

/// Salin semua objek program `src_db` → `tgt_db`. Sesi `tgt` harus sudah `USE tgt_db`.
/// `rename` (fitur Gabung): nama objek diberi prefix dan rujukan ke database sumber ditulis ulang.
pub fn copy_all(
    src: &mut Conn,
    tgt: &mut Conn,
    src_db: &str,
    tgt_db: &str,
    rename: Option<&Rename>,
    progress: &dyn Fn(String),
) -> Vec<TableResult> {
    let mut results = Vec::new();
    let mut objs = read_objects(src, src_db, &mut results);
    if let Some(rn) = rename {
        let mut ok = Vec::with_capacity(objs.len());
        for mut o in objs {
            match apply_rename(&mut o, rn, src_db, tgt_db) {
                Ok(()) => ok.push(o),
                Err(e) => {
                    o.source = format!("{src_db}.{}", o.name);
                    results.push(result(&o, "gagal", e, &o.sql));
                }
            }
        }
        objs = ok;
    }
    if objs.is_empty() {
        return results;
    }
    let have = existing(tgt, tgt_db);
    let users: Option<HashSet<String>> = tgt
        .query::<(String, String), _>("SELECT User, Host FROM mysql.user")
        .ok()
        .map(|v| v.into_iter().map(|(u, h)| format!("{u}@{h}")).collect());

    let mut pending: Vec<Obj> = Vec::new();
    for o in objs {
        if have.contains(&(o.kind.to_string(), o.name.clone())) {
            results.push(result(&o, "dilewati", "Sudah ada di tujuan (tidak ditimpa).", ""));
            continue;
        }
        pending.push(o);
    }

    // Beberapa putaran: view/routine yang bergantung pada objek lain dibuat setelah dependensinya ada.
    let total = pending.len();
    let mut round = 0;
    while !pending.is_empty() && round < 8 {
        round += 1;
        let mut next: Vec<(Obj, String)> = Vec::new();
        let before = pending.len();
        for o in pending {
            progress(format!("{} {} ({}/{})", o.kind, o.name, results.len() + 1, total));
            let base = if o.kind == "VIEW" && rename.is_none() { retarget_db(&o.sql, src_db, tgt_db) } else { o.sql.clone() };
            let base = if o.kind == "EVENT" { disable_event(&base) } else { base };
            let def = definer_of(&base);
            let definer_missing =
                matches!((&def, &users), (Some(d), Some(u)) if !d.to_uppercase().starts_with("CURRENT_USER") && !u.contains(d));
            let mut note = String::new();
            let mut sql = base.clone();
            if definer_missing {
                sql = strip_definer(&base);
                note = format!(
                    "DEFINER {} tidak ada di server tujuan — objek dibuat atas nama user koneksi. ",
                    def.clone().unwrap_or_default()
                );
            }
            let mut r = exec_with_mode(tgt, &o, &sql);
            if let Err(e) = &r {
                // Tidak punya hak membuat objek atas nama user lain (1227) → lepas DEFINER.
                if (e.contains("1227") || e.contains("1449") || e.contains("SUPER")) && !definer_missing && def.is_some() {
                    sql = strip_definer(&base);
                    r = exec_with_mode(tgt, &o, &sql);
                    if r.is_ok() {
                        note = format!(
                            "Tidak berhak memakai DEFINER {} — objek dibuat atas nama user koneksi. ",
                            def.clone().unwrap_or_default()
                        );
                    }
                }
            }
            match r {
                Ok(()) => {
                    let mut msg = format!("{note}{}", o.note);
                    if o.kind == "EVENT" {
                        if !sql.contains("PRESERVE DISABLE") {
                            let _ = tgt.query_drop(format!("ALTER EVENT {} DISABLE", fq(tgt_db, &o.name)));
                        }
                        msg.push_str("Dibuat DISABLE agar tidak berjalan ganda dengan server lama — aktifkan setelah pindah server (ALTER EVENT … ENABLE).");
                    } else if msg.is_empty() {
                        msg = "Dibuat.".into();
                    }
                    let status = if msg.contains("DEFINER") || !o.note.is_empty() { "peringatan" } else { "ok" };
                    results.push(result(&o, status, msg.trim(), &sql));
                }
                Err(e) => {
                    let dependency =
                        e.contains("1146") || e.contains("1305") || e.contains("doesn't exist") || e.contains("does not exist");
                    if dependency && matches!(o.kind, "VIEW" | "FUNCTION" | "PROCEDURE") {
                        next.push((o, e));
                    } else {
                        results.push(result(&o, "gagal", e, &sql));
                    }
                }
            }
        }
        if next.len() == before {
            // Tidak ada kemajuan: laporkan sisa sebagai gagal.
            for (o, e) in next {
                results.push(result(&o, "gagal", format!("{e} — objek yang dirujuk tidak ada di tujuan."), &o.sql));
            }
            return results;
        }
        pending = next.into_iter().map(|(o, _)| o).collect();
    }
    for o in pending {
        results.push(result(&o, "gagal", "Dependensi melingkar / terlalu dalam.", &o.sql));
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definer_strip_and_parse() {
        let v = "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1";
        assert_eq!(strip_definer(v), "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v` AS select 1");
        assert_eq!(definer_of(v).as_deref(), Some("root@%"));
        let t = "CREATE DEFINER='app user'@'10.0.0.%' TRIGGER t BEFORE INSERT ON a FOR EACH ROW SET NEW.x=1";
        assert_eq!(strip_definer(t), "CREATE TRIGGER t BEFORE INSERT ON a FOR EACH ROW SET NEW.x=1");
        assert_eq!(definer_of(t).as_deref(), Some("app user@10.0.0.%"));
        let none = "CREATE VIEW v AS SELECT 'DEFINER=x' AS a";
        assert_eq!(strip_definer(none), none);
        assert_eq!(definer_of(none), None);
    }

    #[test]
    fn retarget_and_disable() {
        let v = "CREATE VIEW `v` AS select `legacy`.`a`.`id` AS `id` from `legacy`.`a`";
        assert_eq!(retarget_db(v, "legacy", "baru"), "CREATE VIEW `v` AS select `baru`.`a`.`id` AS `id` from `baru`.`a`");
        assert_eq!(retarget_db(v, "legacy", "legacy"), v);
        let e = "CREATE DEFINER=`root`@`%` EVENT `e` ON SCHEDULE EVERY 1 DAY STARTS '2020-01-01 00:00:00' ON COMPLETION NOT PRESERVE ENABLE DO DELETE FROM log";
        assert!(disable_event(e).contains("NOT PRESERVE DISABLE DO"));
    }
}
