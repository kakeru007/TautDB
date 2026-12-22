//! Gabung beberapa database menjadi satu database, nama objek diberi prefix per database sumber
//! (mis. `app_hr`.`employees` → `app`.`hr_employees`).
//!
//! Alurnya sama dengan Clone (DDL disesuaikan → CREATE → transfer identitas terverifikasi checksum,
//! FK dipasang ulang setelah SEMUA data dari semua sumber masuk), ditambah:
//! - Pratinjau pemetaan nama: bentrok nama antar-sumber, nama > 64 karakter, dan tabrakan jenis
//!   objek (tabel vs view) di tujuan menjadi temuan `error` yang memblokir eksekusi.
//! - Nama tabel di DDL, `REFERENCES` FK, dan nama constraint FK diberi prefix.
//! - View & trigger: nama, tabel `ON`, dan rujukan `db`.`objek` ditulis ulang. Badan routine/trigger/event
//!   yang menyebut tabel tanpa kualifikasi tidak diubah — dilaporkan sebagai peringatan.

use crate::clone::{self, CloneReport, CloneSpec, TableCopy, TableResult};
use crate::db::{self, fq, q, row_strings};
use crate::objcopy::{self, Rename};
use crate::store;
use crate::transfer::{self, Issue, Progress};
use mysql::prelude::*;
use mysql::{Conn, Row};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::Instant;

const MAX_NAME: usize = 64;

#[derive(Debug, Clone, Deserialize)]
pub struct MergeSource {
    pub db: String,
    /// Boleh kosong (nama dipertahankan) — bentrok tetap dicek.
    #[serde(default)]
    pub prefix: String,
    /// Kosong = semua tabel.
    #[serde(default)]
    pub tables: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MergeSpec {
    pub src_conn: String,
    pub sources: Vec<MergeSource>,
    pub tgt_conn: String,
    pub tgt_db: String,
    #[serde(default)]
    pub convert_innodb: bool,
    #[serde(default)]
    pub fix_zero_dates: bool,
    #[serde(default)]
    pub row_format_dynamic: bool,
    #[serde(default)]
    pub to_utf8mb4: bool,
    /// "skip" | "drop" — perlakuan bila tabel tujuan sudah ada.
    #[serde(default)]
    pub existing: String,
    #[serde(default)]
    pub confirm_drop: bool,
    #[serde(default)]
    pub copy_objects: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PlanItem {
    /// TABLE | VIEW | FUNCTION | PROCEDURE | TRIGGER | EVENT
    pub kind: String,
    pub src_db: String,
    pub name: String,
    pub tgt_name: String,
    /// "buat" | "lewati" | "drop" | "bentrok"
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct MergePlan {
    pub items: Vec<PlanItem>,
    pub issues: Vec<Issue>,
    /// false bila ada temuan `error` (eksekusi diblokir).
    pub ok: bool,
}

/// Objek di satu database sumber (tabel sudah difilter sesuai pilihan).
#[derive(Debug, Clone, Default)]
pub struct SourceObjects {
    pub db: String,
    pub prefix: String,
    pub tables: Vec<String>,
    pub views: Vec<String>,
    pub functions: Vec<String>,
    pub procedures: Vec<String>,
    pub triggers: Vec<String>,
    pub events: Vec<String>,
}

/// Objek yang sudah ada di database tujuan (nama huruf kecil).
#[derive(Debug, Clone, Default)]
pub struct TargetState {
    /// nama → TABLE_TYPE ("BASE TABLE" / "VIEW")
    pub tables: HashMap<String, String>,
    pub functions: HashSet<String>,
    pub procedures: HashSet<String>,
    pub triggers: HashSet<String>,
    pub events: HashSet<String>,
}

// --------------------------------------------------------------------------
// Validasi & perencanaan (murni, diuji unit)
// --------------------------------------------------------------------------

const TARGET_IS_SOURCE: &str = "Database tujuan tidak boleh salah satu database sumber di server yang sama — pakai database baru.";

pub fn validate(spec: &MergeSpec) -> Result<(), String> {
    if spec.sources.is_empty() {
        return Err("Pilih minimal satu database sumber.".into());
    }
    if spec.tgt_db.trim().is_empty() {
        return Err("Isi nama database tujuan.".into());
    }
    let mut seen = HashSet::new();
    for s in &spec.sources {
        if s.db.is_empty() {
            return Err("Nama database sumber kosong.".into());
        }
        if !seen.insert(s.db.as_str()) {
            return Err(format!("Database sumber `{}` dipilih lebih dari sekali.", s.db));
        }
        if !s.prefix.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
            return Err(format!("Prefix `{}` untuk `{}` hanya boleh berisi huruf, angka, _ atau $.", s.prefix, s.db));
        }
    }
    if spec.src_conn == spec.tgt_conn && spec.sources.iter().any(|s| s.db == spec.tgt_db) {
        return Err(TARGET_IS_SOURCE.into());
    }
    if !matches!(spec.existing.as_str(), "" | "skip" | "drop") {
        return Err(format!("Pilihan tabel yang sudah ada '{}' tidak dikenal.", spec.existing));
    }
    if spec.existing == "drop" && !spec.confirm_drop {
        return Err("Opsi DROP tabel yang sudah ada butuh konfirmasi eksplisit.".into());
    }
    Ok(())
}

/// Bangun pemetaan nama sumber → tujuan dan cari bentrok. Tabel & view berbagi namespace di MariaDB;
/// function, procedure, trigger, dan event masing-masing punya namespace sendiri per database.
pub fn build_plan(srcs: &[SourceObjects], tgt: &TargetState, existing: &str) -> MergePlan {
    let mut plan = MergePlan::default();
    let mut seen: HashMap<(&'static str, String), (String, String)> = HashMap::new();
    let mut existing_tables = 0;
    for s in srcs {
        let groups: [(&'static str, &'static str, &Vec<String>); 6] = [
            ("TABLE", "TABLE", &s.tables),
            ("VIEW", "TABLE", &s.views),
            ("FUNCTION", "FUNCTION", &s.functions),
            ("PROCEDURE", "PROCEDURE", &s.procedures),
            ("TRIGGER", "TRIGGER", &s.triggers),
            ("EVENT", "EVENT", &s.events),
        ];
        for (kind, ns, names) in groups {
            for name in names {
                let tgt_name = format!("{}{}", s.prefix, name);
                let low = tgt_name.to_lowercase();
                let obj = format!("{}.{}", s.db, name);
                let mut action = "buat".to_string();
                if tgt_name.chars().count() > MAX_NAME {
                    plan.issues.push(Issue::new(
                        "error",
                        "nama",
                        &obj,
                        format!("Nama tujuan `{tgt_name}` lebih dari {MAX_NAME} karakter — perpendek prefix."),
                    ));
                    action = "bentrok".into();
                }
                if let Some((odb, oname)) = seen.get(&(ns, low.clone())) {
                    plan.issues.push(Issue::new(
                        "error",
                        "bentrok",
                        &obj,
                        format!("`{odb}`.`{oname}` dan `{}`.`{name}` sama-sama menjadi `{tgt_name}` — ubah prefix salah satunya.", s.db),
                    ));
                    action = "bentrok".into();
                } else {
                    seen.insert((ns, low.clone()), (s.db.clone(), name.clone()));
                }
                if action == "buat" {
                    let have = match ns {
                        "TABLE" => tgt.tables.get(&low).map(|t| t.as_str()),
                        "FUNCTION" => tgt.functions.contains(&low).then_some("FUNCTION"),
                        "PROCEDURE" => tgt.procedures.contains(&low).then_some("PROCEDURE"),
                        "TRIGGER" => tgt.triggers.contains(&low).then_some("TRIGGER"),
                        _ => tgt.events.contains(&low).then_some("EVENT"),
                    };
                    match (kind, have) {
                        (_, None) => {}
                        ("TABLE", Some("VIEW")) | ("VIEW", Some("BASE TABLE")) => {
                            plan.issues.push(Issue::new(
                                "error",
                                "bentrok",
                                &obj,
                                format!("Di tujuan sudah ada {} bernama `{tgt_name}`.", if kind == "TABLE" { "view" } else { "tabel" }),
                            ));
                            action = "bentrok".into();
                        }
                        ("TABLE", Some(_)) => {
                            existing_tables += 1;
                            action = if existing == "drop" { "drop".into() } else { "lewati".into() };
                        }
                        _ => action = "lewati".into(),
                    }
                }
                plan.items.push(PlanItem { kind: kind.into(), src_db: s.db.clone(), name: name.clone(), tgt_name, action });
            }
        }
    }
    if existing_tables > 0 {
        let msg = if existing == "drop" {
            format!("{existing_tables} tabel sudah ada di tujuan dan akan di-DROP lalu dibuat ulang.")
        } else {
            format!("{existing_tables} tabel sudah ada di tujuan dan akan dilewati.")
        };
        plan.issues.push(Issue::new("warn", "sudah-ada", "", msg));
    }
    plan.ok = !plan.issues.iter().any(|i| i.level == "error");
    plan
}

// --------------------------------------------------------------------------
// Penulisan ulang nama di SQL (murni, diuji unit)
// --------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Ident {
    name: String,
    quoted: bool,
    start: usize,
    end: usize,
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// Identifier di SQL (bertanda `` ` `` atau polos), melewati string literal dan komentar.
fn idents(sql: &str) -> Vec<Ident> {
    let b = sql.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let c = b[i];
        if c == b'\'' || c == b'"' {
            let mut j = i + 1;
            while j < n {
                if b[j] == b'\\' {
                    j += 2;
                } else if b[j] == c {
                    if j + 1 < n && b[j + 1] == c {
                        j += 2;
                    } else {
                        j += 1;
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            i = j.min(n);
        } else if c == b'#' || (c == b'-' && i + 2 < n && b[i + 1] == b'-' && b[i + 2].is_ascii_whitespace()) {
            while i < n && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && i + 1 < n && b[i + 1] == b'*' {
            if i + 2 < n && b[i + 2] == b'!' {
                // Komentar eksekusi /*!50001 ... */ berisi kode: lewati penandanya saja.
                i += 3;
                while i < n && b[i].is_ascii_digit() {
                    i += 1;
                }
            } else {
                i = sql[i + 2..].find("*/").map(|e| i + 2 + e + 2).unwrap_or(n);
            }
        } else if c == b'`' {
            let mut j = i + 1;
            while j < n {
                if b[j] == b'`' {
                    if j + 1 < n && b[j + 1] == b'`' {
                        j += 2;
                    } else {
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            let end = (j + 1).min(n);
            out.push(Ident { name: sql[i + 1..j.min(n)].replace("``", "`"), quoted: true, start: i, end });
            i = end;
        } else if is_ident_byte(c) {
            let mut j = i;
            while j < n && is_ident_byte(b[j]) {
                j += 1;
            }
            if !c.is_ascii_digit() {
                out.push(Ident { name: sql[i..j].to_string(), quoted: false, start: i, end: j });
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

fn dot_between(sql: &str, a: &Ident, b: &Ident) -> bool {
    sql[a.end..b.start].trim() == "."
}

fn preceded_by_dot(sql: &str, a: &Ident) -> bool {
    sql[..a.start].trim_end().ends_with('.')
}

fn is_kw(id: &Ident, kw: &str) -> bool {
    !id.quoted && id.name.eq_ignore_ascii_case(kw)
}

fn apply_edits(sql: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(sql.len() + 32);
    let mut last = 0;
    for (s, e, t) in edits {
        out.push_str(&sql[last..s]);
        out.push_str(&t);
        last = e;
    }
    out.push_str(&sql[last..]);
    out
}

/// Tulis ulang rujukan `db`.`objek` ke database yang ikut digabung menjadi `tgt_db`.`prefix+objek`.
pub fn rewrite_qualified(sql: &str, prefixes: &HashMap<String, String>, tgt_db: &str) -> String {
    let ids = idents(sql);
    let mut edits = Vec::new();
    let mut k = 0;
    while k + 1 < ids.len() {
        let (a, b) = (&ids[k], &ids[k + 1]);
        let new_old = !a.quoted && (a.name.eq_ignore_ascii_case("NEW") || a.name.eq_ignore_ascii_case("OLD"));
        if !new_old && !preceded_by_dot(sql, a) && dot_between(sql, a, b) {
            if let Some(p) = prefixes.get(&a.name) {
                edits.push((a.start, b.end, format!("{}.{}", q(tgt_db), q(&format!("{p}{}", b.name)))));
                k += 2;
                continue;
            }
        }
        k += 1;
    }
    apply_edits(sql, edits)
}

/// Identifier (boleh `db`.`nama`) mulai token `k`: (start, end, nama, indeks token berikutnya).
fn qualified_at(sql: &str, ids: &[Ident], k: usize) -> Option<(usize, usize, String, usize)> {
    let a = ids.get(k)?;
    match ids.get(k + 1) {
        Some(b) if dot_between(sql, a, b) => Some((a.start, b.end, b.name.clone(), k + 2)),
        _ => Some((a.start, a.end, a.name.clone(), k + 1)),
    }
}

/// Beri prefix pada nama objek di header CREATE (dan tabel `ON` + FOLLOWS/PRECEDES untuk trigger).
/// Mengembalikan (SQL baru, offset awal badan objek di SQL baru).
pub fn rename_object(kind: &str, sql: &str, prefix: &str) -> Result<(String, usize), String> {
    let ids = idents(sql);
    let kw = ids.iter().position(|i| is_kw(i, kind)).ok_or_else(|| format!("Header {kind} tidak dikenali."))?;
    let (s, e, name, mut k) = qualified_at(sql, &ids, kw + 1).ok_or_else(|| format!("Nama {kind} tidak ditemukan."))?;
    let mut edits = vec![(s, e, q(&format!("{prefix}{name}")))];
    let mut body = e;
    if kind == "TRIGGER" {
        let word = |k: usize| ids.get(k).filter(|i| !i.quoted).map(|i| i.name.to_ascii_uppercase()).unwrap_or_default();
        if !matches!(word(k).as_str(), "BEFORE" | "AFTER")
            || !matches!(word(k + 1).as_str(), "INSERT" | "UPDATE" | "DELETE")
            || word(k + 2) != "ON"
        {
            return Err("Header trigger tidak dikenali (BEFORE/AFTER … ON tabel).".into());
        }
        let (ts, te, table, next) = qualified_at(sql, &ids, k + 3).ok_or("Tabel trigger tidak ditemukan.")?;
        edits.push((ts, te, q(&format!("{prefix}{table}"))));
        k = next;
        if word(k) != "FOR" || word(k + 1) != "EACH" || word(k + 2) != "ROW" {
            return Err("Header trigger tidak dikenali (FOR EACH ROW).".into());
        }
        body = ids[k + 2].end;
        k += 3;
        if matches!(word(k).as_str(), "FOLLOWS" | "PRECEDES") {
            let (os, oe, other, _) = qualified_at(sql, &ids, k + 1).ok_or("Nama trigger FOLLOWS/PRECEDES tidak ditemukan.")?;
            edits.push((os, oe, q(&format!("{prefix}{other}"))));
            body = oe;
        }
    }
    // Posisi badan di SQL hasil: geser sebesar selisih panjang penggantian sebelum `body`.
    let shift: isize = edits.iter().filter(|(s, _, _)| *s < body).map(|(s, e, t)| t.len() as isize - (e - s) as isize).sum();
    let new_body = (body as isize + shift).max(0) as usize;
    Ok((apply_edits(sql, edits), new_body))
}

/// Header diberi prefix (`rename_object`), lalu rujukan `db`.`objek` di badan ditulis ulang.
/// Urutan ini penting: tabel `ON db.t` trigger tidak boleh terkena prefix dua kali.
pub fn rename_and_retarget(
    kind: &str,
    sql: &str,
    prefix: &str,
    prefixes: &HashMap<String, String>,
    tgt_db: &str,
) -> Result<(String, usize), String> {
    let (sql, from) = rename_object(kind, sql, prefix)?;
    Ok((format!("{}{}", &sql[..from], rewrite_qualified(&sql[from..], prefixes, tgt_db)), from))
}

/// Nama dari `names` (huruf kecil) yang disebut tanpa kualifikasi database mulai offset `from`.
pub fn unqualified_refs(sql: &str, from: usize, names: &HashSet<String>) -> Vec<String> {
    let ids = idents(sql);
    let mut out: Vec<String> = Vec::new();
    for (k, a) in ids.iter().enumerate() {
        if a.start < from || preceded_by_dot(sql, a) {
            continue;
        }
        if ids.get(k + 1).is_some_and(|b| dot_between(sql, a, b)) {
            continue; // kualifikasi (db. / tabel.) — bukan rujukan tabel itu sendiri
        }
        if names.contains(&a.name.to_lowercase()) && !out.contains(&a.name) {
            out.push(a.name.clone());
        }
    }
    out
}

/// Ganti nama tabel di `CREATE TABLE `nama` (`.
pub fn rename_table_ddl(ddl: &str, new_name: &str) -> String {
    let ids = idents(ddl);
    match ids.iter().position(|i| is_kw(i, "TABLE")).and_then(|k| qualified_at(ddl, &ids, k + 1)) {
        Some((s, e, _, _)) => apply_edits(ddl, vec![(s, e, q(new_name))]),
        None => ddl.to_string(),
    }
}

/// Beri prefix pada nama constraint dan tabel `REFERENCES` sebuah klausa FK. Mengembalikan (klausa, catatan).
/// Rujukan ke database lain yang ikut digabung diarahkan ke tabel berprefix-nya (tanpa kualifikasi);
/// rujukan ke database di luar penggabungan dipertahankan dan diberi catatan.
pub fn rename_fk(fk: &str, prefix: &str, src_db: &str, prefixes: &HashMap<String, String>) -> (String, String) {
    let ids = idents(fk);
    let mut edits = Vec::new();
    let mut note = String::new();
    if let (Some(c), Some(name)) = (ids.first().filter(|i| is_kw(i, "CONSTRAINT")), ids.get(1)) {
        let new = format!("{prefix}{}", name.name);
        if new.chars().count() > MAX_NAME {
            // Lepas nama constraint: server membuat nama otomatis (<tabel>_ibfk_N).
            let fk_kw = ids.iter().find(|i| is_kw(i, "FOREIGN")).map(|i| i.start).unwrap_or(name.end);
            edits.push((c.start, fk_kw, String::new()));
            note = format!("Nama constraint `{new}` > {MAX_NAME} karakter — nama dibuat otomatis oleh server. ");
        } else if !prefix.is_empty() {
            edits.push((name.start, name.end, q(&new)));
        }
    }
    if let Some(k) = ids.iter().position(|i| is_kw(i, "REFERENCES")) {
        if let Some((s, e, table, _)) = qualified_at(fk, &ids, k + 1) {
            let qualified = ids.get(k + 2).is_some_and(|b| dot_between(fk, &ids[k + 1], b));
            let db = if qualified { ids[k + 1].name.clone() } else { src_db.to_string() };
            match prefixes.get(&db) {
                Some(p) => edits.push((s, e, q(&format!("{p}{table}")))),
                None => note.push_str(&format!("Merujuk `{db}`.`{table}` yang tidak ikut digabung — dipertahankan apa adanya. ")),
            }
        }
    }
    (apply_edits(fk, edits), note)
}

// --------------------------------------------------------------------------
// Baca server & eksekusi
// --------------------------------------------------------------------------

fn list(conn: &mut Conn, sql: &str, db: &str) -> Vec<String> {
    conn.exec::<Row, _, _>(sql, (db,))
        .map(|r| r.iter().filter_map(|x| row_strings(x).first().cloned().flatten()).collect())
        .unwrap_or_default()
}

const ROUTINES: &str = "SELECT ROUTINE_NAME FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA=? AND ROUTINE_TYPE=";

fn read_sources(src: &mut Conn, spec: &MergeSpec) -> Result<Vec<SourceObjects>, String> {
    let mut out = Vec::new();
    for s in &spec.sources {
        let all = db::tables(src, &s.db)?;
        let mut o = SourceObjects { db: s.db.clone(), prefix: s.prefix.clone(), ..Default::default() };
        o.tables = all
            .iter()
            .filter(|t| t.table_type == "BASE TABLE")
            .map(|t| t.name.clone())
            .filter(|n| s.tables.is_empty() || s.tables.contains(n))
            .collect();
        if spec.copy_objects {
            o.views = all.iter().filter(|t| t.table_type == "VIEW").map(|t| t.name.clone()).collect();
            o.functions = list(src, &format!("{ROUTINES}'FUNCTION' ORDER BY 1"), &s.db);
            o.procedures = list(src, &format!("{ROUTINES}'PROCEDURE' ORDER BY 1"), &s.db);
            o.triggers = list(src, "SELECT TRIGGER_NAME FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA=? ORDER BY 1", &s.db);
            o.events = list(src, "SELECT EVENT_NAME FROM information_schema.EVENTS WHERE EVENT_SCHEMA=? ORDER BY 1", &s.db);
        }
        out.push(o);
    }
    Ok(out)
}

fn read_target(tgt: &mut Conn, tgt_db: &str) -> Result<TargetState, String> {
    let low = |v: Vec<String>| v.into_iter().map(|x| x.to_lowercase()).collect::<HashSet<_>>();
    Ok(TargetState {
        tables: db::tables(tgt, tgt_db)?.into_iter().map(|t| (t.name.to_lowercase(), t.table_type)).collect(),
        functions: low(list(tgt, &format!("{ROUTINES}'FUNCTION'"), tgt_db)),
        procedures: low(list(tgt, &format!("{ROUTINES}'PROCEDURE'"), tgt_db)),
        triggers: low(list(tgt, "SELECT TRIGGER_NAME FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA=?", tgt_db)),
        events: low(list(tgt, "SELECT EVENT_NAME FROM information_schema.EVENTS WHERE EVENT_SCHEMA=?", tgt_db)),
    })
}

fn plan_with(src: &mut Conn, tgt: &mut Conn, spec: &MergeSpec) -> Result<(MergePlan, Vec<SourceObjects>), String> {
    // `validate` hanya membandingkan profil; dua profil berbeda bisa menuju server yang sama.
    for s in &spec.sources {
        if db::same_database(src, &s.db, tgt, &spec.tgt_db)? {
            return Err(TARGET_IS_SOURCE.into());
        }
    }
    let srcs = read_sources(src, spec)?;
    let tstate = read_target(tgt, &spec.tgt_db)?;
    Ok((build_plan(&srcs, &tstate, &spec.existing), srcs))
}

/// Pratinjau pemetaan (hanya membaca kedua server).
pub fn preflight(spec: &MergeSpec) -> Result<MergePlan, String> {
    // Pratinjau tidak mengeksekusi apa pun: konfirmasi DROP belum diperlukan di sini.
    let mut s = spec.clone();
    s.confirm_drop = true;
    validate(&s)?;
    let sc = store::get(&spec.src_conn)?;
    let tc = store::get(&spec.tgt_conn)?;
    if sc.engine_kind() == crate::driver::Engine::Postgres || tc.engine_kind() == crate::driver::Engine::Postgres {
        if sc.engine_kind() != tc.engine_kind() {
            return Err("Gabung PostgreSQL hanya bisa antar server PostgreSQL. Untuk lintas engine gunakan Transfer.".into());
        }
        return crate::merge_pg::preflight(spec, &sc, &tc);
    }
    crate::driver::require_mysql_family(&sc, "Gabung Database")?;
    crate::driver::require_mysql_family(&tc, "Gabung Database")?;
    let mut src = db::connect(&sc, None)?;
    let mut tgt = db::connect(&tc, None)?;
    db::tune_long_session(&mut src);
    db::tune_long_session(&mut tgt);
    Ok(plan_with(&mut src, &mut tgt, spec)?.0)
}

pub fn run(spec: &MergeSpec, job: &str, progress: &dyn Fn(Progress)) -> CloneReport {
    let names: Vec<&str> = spec.sources.iter().map(|s| s.db.as_str()).collect();
    let mut rep = clone::new_report("merge", &names.join(", "), &spec.tgt_db);
    let t0 = Instant::now();
    if let Err(e) = run_inner(spec, job, progress, &mut rep) {
        rep.issues.push(Issue::new("error", "gabung", &spec.tgt_db, e));
    }
    clone::finalize(&mut rep, t0);
    rep
}

fn run_inner(spec: &MergeSpec, job: &str, progress: &dyn Fn(Progress), rep: &mut CloneReport) -> Result<(), String> {
    validate(spec)?;
    let sc = store::get(&spec.src_conn)?;
    let tc = store::get(&spec.tgt_conn)?;
    if sc.engine_kind() == crate::driver::Engine::Postgres || tc.engine_kind() == crate::driver::Engine::Postgres {
        if sc.engine_kind() != tc.engine_kind() {
            return Err("Gabung PostgreSQL hanya bisa antar server PostgreSQL. Untuk lintas engine gunakan Transfer.".into());
        }
        return crate::merge_pg::run_inner(spec, &sc, &tc, job, progress, rep);
    }
    crate::driver::require_mysql_family(&sc, "Gabung Database")?;
    crate::driver::require_mysql_family(&tc, "Gabung Database")?;
    let mut src = db::connect(&sc, None)?;
    let mut tgt = db::connect(&tc, None)?;
    db::tune_long_session(&mut src);
    db::tune_long_session(&mut tgt);

    // Rencana dihitung ulang dari keadaan server saat ini — bukan dari pratinjau di UI.
    let (plan, srcs) = plan_with(&mut src, &mut tgt, spec)?;
    rep.issues.extend(plan.issues.iter().cloned());
    if !plan.ok {
        return Err("Penggabungan tidak dijalankan: ada bentrok nama atau nama terlalu panjang (lihat temuan).".into());
    }
    let prefixes: HashMap<String, String> = spec.sources.iter().map(|s| (s.db.clone(), s.prefix.clone())).collect();
    // adapt_ddl hanya membaca flag penyesuaian DDL.
    let flags = CloneSpec {
        copy_owner: false,
        copy_large_objects: false,
        src_conn: spec.src_conn.clone(),
        src_db: String::new(),
        tgt_conn: spec.tgt_conn.clone(),
        tgt_db: spec.tgt_db.clone(),
        tables: vec![],
        convert_innodb: spec.convert_innodb,
        fix_zero_dates: spec.fix_zero_dates,
        row_format_dynamic: spec.row_format_dynamic,
        to_utf8mb4: spec.to_utf8mb4,
        existing: spec.existing.clone(),
        confirm_drop: spec.confirm_drop,
        copy_objects: spec.copy_objects,
    };

    tgt.query_drop(format!("CREATE DATABASE IF NOT EXISTS {} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci", q(&spec.tgt_db)))
        .map_err(db::err)?;
    tgt.query_drop(format!("USE {}", q(&spec.tgt_db))).map_err(db::err)?;

    let tables: Vec<&PlanItem> = plan.items.iter().filter(|i| i.kind == "TABLE").collect();
    let total = tables.len() as u64;
    // (tabel tujuan, klausa FK, catatan)
    let mut pending_fks: Vec<(String, String, String)> = Vec::new();

    for (i, it) in tables.iter().enumerate() {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            return Err("Dibatalkan oleh pengguna.".into());
        }
        db::ensure_alive(&mut src, &sc, None)?;
        db::ensure_alive(&mut tgt, &tc, Some(&spec.tgt_db))?;
        let t0 = Instant::now();
        let label = format!("[{}/{}] {}.{} → {}", i + 1, total, it.src_db, it.name, it.tgt_name);
        progress(Progress { job: job.into(), stage: "tabel".into(), done: i as u64, total, message: label.clone() });
        let mut res = TableResult {
            table: it.tgt_name.clone(),
            status: "ok".into(),
            source: format!("{}.{}", it.src_db, it.name),
            ..Default::default()
        };
        match it.action.as_str() {
            "lewati" => {
                res.status = "dilewati".into();
                res.message = "Tabel sudah ada di tujuan.".into();
                clone::emit_table_done(progress, job, (i + 1) as u64, total, &label, &res, t0.elapsed().as_millis());
                rep.tables.push(res);
                continue;
            }
            "drop" => {
                if let Err(e) = clone::drop_target_table(&mut tgt, &spec.tgt_db, &it.tgt_name) {
                    res.status = "gagal".into();
                    res.message = e;
                    clone::emit_table_done(progress, job, (i + 1) as u64, total, &label, &res, t0.elapsed().as_millis());
                    rep.tables.push(res);
                    continue;
                }
            }
            _ => {}
        }
        let ddl: Option<(String, String)> = src.query_first(format!("SHOW CREATE TABLE {}", fq(&it.src_db, &it.name))).map_err(db::err)?;
        let Some((_, ddl)) = ddl else { continue };
        let (new_ddl, fks) = clone::adapt_ddl(&ddl, &flags);
        let new_ddl = rename_table_ddl(&new_ddl, &it.tgt_name);
        let prefix = prefixes.get(&it.src_db).cloned().unwrap_or_default();
        let c = TableCopy {
            src_conn: &spec.src_conn,
            src_db: &it.src_db,
            src_table: &it.name,
            tgt_conn: &spec.tgt_conn,
            tgt_db: &spec.tgt_db,
            tgt_table: &it.tgt_name,
            fix_zero_dates: spec.fix_zero_dates,
        };
        if clone::create_and_copy(&mut tgt, &c, new_ddl, &mut res, job, &label, progress)? {
            for fk in fks {
                let (fk, note) = rename_fk(&fk, &prefix, &it.src_db, &prefixes);
                pending_fks.push((it.tgt_name.clone(), fk, note));
            }
        }
        clone::emit_table_done(progress, job, (i + 1) as u64, total, &label, &res, t0.elapsed().as_millis());
        rep.tables.push(res);
    }

    db::ensure_alive(&mut src, &sc, None)?;
    db::ensure_alive(&mut tgt, &tc, Some(&spec.tgt_db))?;

    // FK setelah data dari SEMUA sumber masuk: rujukan antar-database yang digabung juga tervalidasi.
    let n = pending_fks.len() as u64;
    for (k, (table, fk, note)) in pending_fks.iter().enumerate() {
        progress(Progress { job: job.into(), stage: "fk".into(), done: k as u64, total: n, message: format!("Foreign key {table}: {fk}") });
        let sql = format!("ALTER TABLE {} ADD {fk}", fq(&spec.tgt_db, table));
        let (status, message) = match tgt.query_drop(&sql) {
            Ok(_) => ("ok", format!("{note}Terpasang & seluruh data lolos validasi referensial.")),
            Err(e) => ("gagal", format!("{note}{e}. Kemungkinan ada baris anak yatim atau tabel rujukan tidak ikut digabung.")),
        };
        rep.foreign_keys.push(TableResult { table: table.clone(), status: status.into(), message, ddl: sql, ..Default::default() });
    }

    // Objek program terakhir: trigger tidak boleh menyala saat data dimuat, view butuh tabelnya.
    if spec.copy_objects {
        for s in &srcs {
            if transfer::CANCEL.load(Ordering::SeqCst) {
                return Err("Dibatalkan oleh pengguna.".into());
            }
            let local: HashSet<String> = db::tables(&mut src, &s.db)?
                .into_iter()
                .map(|t| t.name)
                .chain(s.functions.iter().cloned())
                .chain(s.procedures.iter().cloned())
                .map(|x| x.to_lowercase())
                .collect();
            let rn = Rename { prefix: &s.prefix, prefixes: &prefixes, local_names: &local };
            let emit = |m: String| {
                progress(Progress { job: job.into(), stage: "objek".into(), done: 0, total: 0, message: format!("Objek {}: {m}", s.db) })
            };
            let objs = objcopy::copy_all(&mut src, &mut tgt, &s.db, &spec.tgt_db, Some(&rn), &emit);
            rep.objects.extend(objs);
        }
    }
    progress(Progress { job: job.into(), stage: "selesai".into(), done: total, total, message: "Selesai".into() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pfx(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    fn spec(sources: &[(&str, &str)]) -> MergeSpec {
        MergeSpec {
            src_conn: "s".into(),
            sources: sources.iter().map(|(d, p)| MergeSource { db: d.to_string(), prefix: p.to_string(), tables: vec![] }).collect(),
            tgt_conn: "t".into(),
            tgt_db: "app".into(),
            convert_innodb: true,
            fix_zero_dates: true,
            row_format_dynamic: true,
            to_utf8mb4: false,
            existing: "skip".into(),
            confirm_drop: false,
            copy_objects: true,
        }
    }

    #[test]
    fn validate_spec() {
        assert!(validate(&spec(&[("app_hr", "hr_"), ("app_sales", "sales_")])).is_ok());
        assert!(validate(&spec(&[])).is_err());
        assert!(validate(&spec(&[("a", "x-"), ("b", "")])).unwrap_err().contains("Prefix"));
        assert!(validate(&spec(&[("a", "x_"), ("a", "y_")])).unwrap_err().contains("lebih dari sekali"));
        let mut s = spec(&[("app", ""), ("app_hr", "hr_")]);
        assert!(validate(&s).is_ok(), "server berbeda boleh");
        s.tgt_conn = "s".into();
        assert!(validate(&s).unwrap_err().contains("salah satu database sumber"));
        let mut d = spec(&[("a", "a_")]);
        d.existing = "drop".into();
        assert!(validate(&d).is_err());
        d.confirm_drop = true;
        assert!(validate(&d).is_ok());
    }

    #[test]
    fn plan_detects_collisions_and_existing() {
        let a = SourceObjects {
            db: "app".into(),
            prefix: "".into(),
            tables: vec!["hr_emp".into(), "city".into(), "v_x".into()],
            ..Default::default()
        };
        let b = SourceObjects {
            db: "app_hr".into(),
            prefix: "hr_".into(),
            tables: vec!["emp".into(), "leave".into()],
            views: vec!["city".into()],
            triggers: vec!["emp".into()],
            ..Default::default()
        };
        let mut t = TargetState::default();
        t.tables.insert("hr_leave".into(), "BASE TABLE".into());
        t.tables.insert("v_x".into(), "VIEW".into());
        let p = build_plan(&[a, b], &t, "skip");
        assert!(!p.ok);
        let errs: Vec<&str> = p.issues.iter().filter(|i| i.level == "error").map(|i| i.object.as_str()).collect();
        assert_eq!(errs.iter().filter(|o| **o == "app_hr.emp").count(), 1, "app.hr_emp vs app_hr.emp; trigger beda namespace: {errs:?}");
        assert!(errs.contains(&"app.v_x"), "tabel vs view yang sudah ada: {errs:?}");
        assert!(!errs.contains(&"app_hr.city"), "view hr_city ≠ tabel city");
        let leave = p.items.iter().find(|i| i.name == "leave").unwrap();
        assert_eq!((leave.tgt_name.as_str(), leave.action.as_str()), ("hr_leave", "lewati"));
        assert!(p.issues.iter().any(|i| i.level == "warn" && i.message.contains("1 tabel sudah ada")));

        let long = SourceObjects { db: "x".into(), prefix: "p".repeat(60), tables: vec!["tabel".into()], ..Default::default() };
        let p = build_plan(&[long], &TargetState::default(), "drop");
        assert!(!p.ok && p.issues[0].message.contains("64"));
    }

    #[test]
    fn table_ddl_and_fk() {
        let ddl = "CREATE TABLE `alamat` (\n  `id` int(11) NOT NULL\n) ENGINE=InnoDB";
        assert!(rename_table_ddl(ddl, "lg_alamat").starts_with("CREATE TABLE `lg_alamat` (\n  `id`"));

        let p = pfx(&[("legacy", "lg_"), ("legacy_b", "b_")]);
        let fk = "CONSTRAINT `fk_alamat_kota` FOREIGN KEY (`kota_id`) REFERENCES `kota` (`id`) ON DELETE CASCADE";
        let (out, note) = rename_fk(fk, "lg_", "legacy", &p);
        assert_eq!(out, "CONSTRAINT `lg_fk_alamat_kota` FOREIGN KEY (`kota_id`) REFERENCES `lg_kota` (`id`) ON DELETE CASCADE");
        assert!(note.is_empty());
        // Rujukan lintas database yang ikut digabung → tabel berprefix di database tujuan.
        let (out, _) = rename_fk("CONSTRAINT `f` FOREIGN KEY (`k`) REFERENCES `legacy_b`.`kota` (`id`)", "lg_", "legacy", &p);
        assert_eq!(out, "CONSTRAINT `lg_f` FOREIGN KEY (`k`) REFERENCES `b_kota` (`id`)");
        // Database di luar penggabungan dipertahankan.
        let ext = "CONSTRAINT `f` FOREIGN KEY (`k`) REFERENCES `master`.`kota` (`id`)";
        let (out, note) = rename_fk(ext, "lg_", "legacy", &p);
        assert_eq!(out, "CONSTRAINT `lg_f` FOREIGN KEY (`k`) REFERENCES `master`.`kota` (`id`)");
        assert!(note.contains("master"));
        // Nama constraint terlalu panjang → dilepas, server memberi nama otomatis.
        let long = format!("CONSTRAINT `{}` FOREIGN KEY (`k`) REFERENCES `kota` (`id`)", "f".repeat(62));
        let (out, note) = rename_fk(&long, "lg_", "legacy", &p);
        assert_eq!(out, "FOREIGN KEY (`k`) REFERENCES `lg_kota` (`id`)");
        assert!(note.contains("otomatis"));
    }

    #[test]
    fn rewrite_view_and_routine_refs() {
        let p = pfx(&[("legacy", "lg_")]);
        let v = "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v_alamat` AS select `a`.`id` AS `id`,`legacy`.`f_pajak`(1) AS `p`,'`legacy`.`x`' AS `s` from (`legacy`.`alamat` `a` join `legacy`.`kota` `k` on(`k`.`id` = `a`.`kota_id`)) where `legacy`.`kota`.`id` > 0";
        let (out, _) = rename_and_retarget("VIEW", v, "lg_", &p, "merged").unwrap();
        assert!(out.contains("VIEW `lg_v_alamat` AS select `a`.`id`"), "{out}");
        assert!(out.contains("`merged`.`lg_f_pajak`(1)"), "{out}");
        assert!(out.contains("from (`merged`.`lg_alamat` `a` join `merged`.`lg_kota` `k`"), "{out}");
        assert!(out.contains("`merged`.`lg_kota`.`id` > 0"), "{out}");
        assert!(out.contains("'`legacy`.`x`'"), "string literal tidak boleh berubah: {out}");

        // Rujukan polos ke database sumber juga ditulis ulang; NEW./OLD. tidak; tabel ON tidak dobel prefix.
        let t = "CREATE DEFINER=`root`@`%` trigger trg_kota BEFORE INSERT ON legacy.kota FOR EACH ROW SET NEW.nama = (SELECT nama FROM legacy.alias LIMIT 1)";
        let (out, body) = rename_and_retarget("TRIGGER", t, "lg_", &p, "merged").unwrap();
        assert_eq!(
            out,
            "CREATE DEFINER=`root`@`%` trigger `lg_trg_kota` BEFORE INSERT ON `lg_kota` FOR EACH ROW SET NEW.nama = (SELECT nama FROM `merged`.`lg_alias` LIMIT 1)"
        );
        assert_eq!(&out[body..], " SET NEW.nama = (SELECT nama FROM `merged`.`lg_alias` LIMIT 1)");

        let f = "CREATE TRIGGER `t2` AFTER UPDATE ON `kota` FOR EACH ROW FOLLOWS `t1` INSERT INTO log VALUES (OLD.id)";
        let (out, body) = rename_object("TRIGGER", f, "lg_").unwrap();
        assert_eq!(out, "CREATE TRIGGER `lg_t2` AFTER UPDATE ON `lg_kota` FOR EACH ROW FOLLOWS `lg_t1` INSERT INTO log VALUES (OLD.id)");
        let names: HashSet<String> = ["log".to_string(), "kota".into(), "id".into()].into_iter().collect();
        assert_eq!(unqualified_refs(&out, body, &names), vec!["log".to_string()], "OLD.id bukan rujukan tabel");

        let r = "CREATE DEFINER=`root`@`%` PROCEDURE `p_hitung`(OUT n INT)\nBEGIN SELECT COUNT(*) INTO n FROM kota; END";
        let (out, body) = rename_object("PROCEDURE", r, "lg_").unwrap();
        assert!(out.contains("PROCEDURE `lg_p_hitung`(OUT n INT)"), "{out}");
        assert_eq!(unqualified_refs(&out, body, &names), vec!["kota".to_string()]);
        assert!(rename_object("TRIGGER", "CREATE TRIGGER x", "p_").is_err());
    }
}
