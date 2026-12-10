//! View, Function, dan Procedure PostgreSQL: daftar, definisi, simpan, hapus, parameter, dan jalankan.
//!
//! Function/procedure dikenali dengan tanda tangannya (`nama(argumen)`), karena PostgreSQL mengizinkan
//! overload. Simpan berjalan dalam SATU transaksi (DDL PostgreSQL transaksional): `CREATE OR REPLACE`
//! dulu; bila server menolak karena kolom view atau tipe kembalian berubah, objek lama di-DROP lalu
//! dibuat ulang dalam transaksi yang sama, dengan komentar, hak akses, dan owner dibawa. Sebelum COMMIT,
//! isi schema dibandingkan dengan keadaan sebelum menyimpan: definisi yang ternyata menimpa objek lain,
//! membuat objek di schema lain, atau tidak mengubah apa pun dibatalkan (ROLLBACK).

use crate::driver::pg::{self, pg_err};
use crate::driver::Engine;
use crate::dump_pg::{PgReader, Piece};
use crate::objects::{ObjectInfo, Param, RoutineRunResult, RoutineRunSpec, SaveResult, SaveSpec};
use crate::store::ConnConfig;
use postgres::{Client, SimpleQueryMessage};
use std::collections::HashMap;

const PG: Engine = Engine::Postgres;

pub fn list(client: &mut Client, schema: &str) -> Result<Vec<ObjectInfo>, String> {
    let mut out = Vec::new();
    let views = client
        .query(
            "SELECT c.relname::text, CASE WHEN c.relkind = 'm' THEN 'Materialized View' ELSE 'View' END, \
             pg_get_userbyid(c.relowner)::text, COALESCE(obj_description(c.oid, 'pg_class'), '') \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('v', 'm') \
             AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'e') \
             ORDER BY c.relname",
            &[&schema],
        )
        .map_err(pg_err)?;
    for r in views {
        out.push(ObjectInfo {
            name: r.get(0),
            kind: "VIEW".into(),
            detail: r.get(1),
            definer: r.get(2),
            modified: String::new(),
            comment: r.get(3),
        });
    }
    let routines = client
        .query(
            "SELECT p.proname::text || '(' || pg_get_function_identity_arguments(p.oid) || ')' AS sig, \
             CASE p.prokind WHEN 'p' THEN 'PROCEDURE' ELSE 'FUNCTION' END AS kind, \
             CASE WHEN p.prokind = 'p' THEN '' ELSE 'RETURNS ' || pg_get_function_result(p.oid) || ' · ' END || l.lanname::text, \
             pg_get_userbyid(p.proowner)::text, COALESCE(obj_description(p.oid, 'pg_proc'), '') \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace JOIN pg_language l ON l.oid = p.prolang \
             WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') \
             AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass AND d.objid = p.oid AND d.deptype = 'e') \
             ORDER BY kind, sig",
            &[&schema],
        )
        .map_err(pg_err)?;
    for r in routines {
        out.push(ObjectInfo {
            name: r.get(0),
            kind: r.get(1),
            detail: r.get(2),
            definer: r.get(3),
            modified: String::new(),
            comment: r.get(4),
        });
    }
    Ok(out)
}

/// Function/procedure menurut tanda tangan `nama(argumen)`.
struct Routine {
    oid: u32,
    is_proc: bool,
    name: String,
}

fn routine(client: &mut Client, schema: &str, kind: &str, sig: &str) -> Result<Routine, String> {
    let r = client
        .query_opt(
            "SELECT p.oid, p.prokind = 'p', p.proname::text FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') \
             AND p.proname::text || '(' || pg_get_function_identity_arguments(p.oid) || ')' = $2",
            &[&schema, &sig],
        )
        .map_err(pg_err)?
        .ok_or_else(|| format!("{kind} {schema}.{sig} tidak ditemukan — muat ulang daftar objek."))?;
    let out = Routine { oid: r.get(0), is_proc: r.get(1), name: r.get(2) };
    if out.is_proc != (kind == "PROCEDURE") {
        return Err(format!("{sig} bukan {kind}."));
    }
    Ok(out)
}

pub fn ddl(client: &mut Client, schema: &str, kind: &str, name: &str) -> Result<String, String> {
    if kind == "VIEW" {
        return view_ddl(client, schema, name);
    }
    let r = routine(client, schema, kind, name)?;
    let def: String = client.query_one("SELECT pg_get_functiondef($1)", &[&r.oid]).map_err(pg_err)?.get(0);
    Ok(format!("{};", def.trim_end()))
}

fn view_ddl(client: &mut Client, schema: &str, name: &str) -> Result<String, String> {
    let r = client
        .query_opt(
            "SELECT c.relkind = 'm', pg_get_viewdef(c.oid, true), \
             COALESCE(array_to_string(ARRAY(SELECT o FROM unnest(c.reloptions) o WHERE o NOT LIKE 'check\\_option=%'), ', '), ''), \
             COALESCE((SELECT upper(substr(o, 14)) FROM unnest(c.reloptions) o WHERE o LIKE 'check\\_option=%' LIMIT 1), '') \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('v', 'm')",
            &[&schema, &name],
        )
        .map_err(pg_err)?
        .ok_or_else(|| format!("View {schema}.{name} tidak ditemukan."))?;
    let (mat, def, opts, check): (bool, Option<String>, String, String) = (r.get(0), r.get(1), r.get(2), r.get(3));
    let def = def.unwrap_or_default();
    let def = def.trim().trim_end_matches(';').trim_end();
    let with = if opts.is_empty() { String::new() } else { format!(" WITH ({opts})") };
    let fq = PG.fq(schema, name);
    Ok(if mat {
        format!("CREATE MATERIALIZED VIEW {fq}{with} AS\n{def};")
    } else {
        let check = if check.is_empty() { String::new() } else { format!("\n  WITH {check} CHECK OPTION") };
        format!("CREATE OR REPLACE VIEW {fq}{with} AS\n{def}{check};")
    })
}

/// Satu statement saja (pemecah PostgreSQL: `$$`, `BEGIN ATOMIC`, komentar bersarang).
fn single_statement(sql: &str) -> Result<String, String> {
    let mut rd = PgReader::new(std::io::Cursor::new(sql.as_bytes().to_vec()));
    let mut v = Vec::new();
    while let Some(p) = rd.next_piece() {
        match p? {
            Piece::Stmt(_, t) => v.push(t),
            Piece::Copy(..) => return Err("COPY tidak diizinkan di definisi objek.".into()),
        }
    }
    match v.len() {
        1 => Ok(crate::query::strip_leading_comments(&v[0]).trim().to_string()),
        0 => Err("Definisi kosong.".into()),
        n => Err(format!("Definisi berisi {n} statement — tulis tepat satu CREATE.")),
    }
}

/// Jenis objek dari kepala statement: ("VIEW" | "MATERIALIZED VIEW" | "FUNCTION" | "PROCEDURE", sudah OR REPLACE?).
pub(crate) fn parse_header(stmt: &str) -> Result<(&'static str, bool), String> {
    let w: Vec<String> =
        stmt.split(|c: char| c.is_whitespace() || c == '(').filter(|x| !x.is_empty()).take(5).map(str::to_uppercase).collect();
    let at = |i: usize| w.get(i).map(String::as_str).unwrap_or("");
    if at(0) != "CREATE" {
        return Err("Definisi harus diawali CREATE (CREATE VIEW / FUNCTION / PROCEDURE …).".into());
    }
    let or_replace = at(1) == "OR" && at(2) == "REPLACE";
    let i = if or_replace { 3 } else { 1 };
    let kind = match (at(i), at(i + 1)) {
        ("VIEW", _) | ("RECURSIVE", "VIEW") => "VIEW",
        ("MATERIALIZED", "VIEW") => "MATERIALIZED VIEW",
        ("FUNCTION", _) => "FUNCTION",
        ("PROCEDURE", _) => "PROCEDURE",
        ("TEMP" | "TEMPORARY", _) => return Err("Objek sementara (TEMP) tidak disimpan di schema — hapus TEMP.".into()),
        (x, _) => return Err(format!("CREATE {x} tidak didukung di sini — hanya VIEW, MATERIALIZED VIEW, FUNCTION, atau PROCEDURE.")),
    };
    if kind == "MATERIALIZED VIEW" && or_replace {
        return Err("PostgreSQL tidak mengenal CREATE OR REPLACE MATERIALIZED VIEW — tulis CREATE MATERIALIZED VIEW.".into());
    }
    Ok((kind, or_replace))
}

/// Keadaan satu objek di schema (untuk membandingkan sebelum/sesudah menyimpan).
#[derive(Clone)]
struct Snap {
    name: String,
    hash: String,
    /// Kata kunci DROP/ALTER/COMMENT: VIEW | MATERIALIZED VIEW | FUNCTION | PROCEDURE.
    kw: &'static str,
    /// Nama lengkap untuk DROP/ALTER (`"s"."f"(a integer)`).
    ident: String,
}

fn snapshot(client: &mut Client, schema: &str, views: bool) -> Result<HashMap<u32, Snap>, String> {
    let sql = if views {
        "SELECT c.oid, c.relname::text, \
         md5(c.relkind::text || COALESCE(pg_get_viewdef(c.oid), '') || COALESCE(array_to_string(c.reloptions, ','), '')), \
         c.relkind = 'm', format('%I.%I', n.nspname, c.relname) \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ('v', 'm')"
    } else {
        "SELECT p.oid, p.proname::text || '(' || pg_get_function_identity_arguments(p.oid) || ')', \
         md5(pg_get_functiondef(p.oid)), p.prokind = 'p', \
         format('%I.%I(%s)', n.nspname, p.proname, pg_get_function_identity_arguments(p.oid)) \
         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1 AND p.prokind IN ('f', 'p')"
    };
    Ok(client
        .query(sql, &[&schema])
        .map_err(pg_err)?
        .into_iter()
        .map(|r| {
            let flag: bool = r.get(3);
            let kw = match (views, flag) {
                (true, true) => "MATERIALIZED VIEW",
                (true, false) => "VIEW",
                (false, true) => "PROCEDURE",
                (false, false) => "FUNCTION",
            };
            (r.get(0), Snap { name: r.get(1), hash: r.get(2), kw, ident: r.get(4) })
        })
        .collect())
}

/// Komentar, hak akses, dan owner objek lama (dibawa bila objek dibuat ulang atau diganti nama).
struct Props {
    owner: String,
    acl: Option<String>,
    comment: Option<String>,
}

fn props(client: &mut Client, oid: u32, views: bool) -> Result<Props, String> {
    let sql = if views {
        "SELECT pg_get_userbyid(relowner)::text, relacl::text, obj_description(oid, 'pg_class') FROM pg_class WHERE oid = $1"
    } else {
        "SELECT pg_get_userbyid(proowner)::text, proacl::text, obj_description(oid, 'pg_proc') FROM pg_proc WHERE oid = $1"
    };
    let r = client.query_one(sql, &[&oid]).map_err(pg_err)?;
    Ok(Props { owner: r.get(0), acl: r.get(1), comment: r.get(2) })
}

fn carry_props(client: &mut Client, p: &Props, t: &Snap, executed: &mut Vec<String>, notes: &mut Vec<String>) -> Result<(), String> {
    let on_kw = if t.kw.ends_with("VIEW") { "TABLE" } else { t.kw };
    let mut stmts: Vec<String> = Vec::new();
    if let Some(cm) = &p.comment {
        let s: String = client
            .query_one("SELECT format('COMMENT ON %s %s IS %L', $1::text, $2::text, $3::text)", &[&t.kw, &t.ident, cm])
            .map_err(pg_err)?
            .get(0);
        stmts.push(s);
    }
    if let Some(acl) = &p.acl {
        // Objek baru memberi hak bawaan (mis. EXECUTE untuk PUBLIC); samakan persis dengan objek lama.
        stmts.push(format!("REVOKE ALL ON {on_kw} {} FROM PUBLIC", t.ident));
        let rows = client
            .query(
                "SELECT format('GRANT %s ON %s %s TO %s%s', a.privilege_type, $2::text, $3::text, \
                 CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE quote_ident(pg_get_userbyid(a.grantee)) END, \
                 CASE WHEN a.is_grantable THEN ' WITH GRANT OPTION' ELSE '' END) \
                 FROM aclexplode($1::text::aclitem[]) a ORDER BY 1",
                &[acl, &on_kw, &t.ident],
            )
            .map_err(pg_err)?;
        stmts.extend(rows.into_iter().map(|r| r.get::<_, String>(0)));
    }
    for s in stmts {
        client.batch_execute(&s).map_err(|e| format!("Gagal membawa hak akses/komentar objek lama ({s}): {}", pg_err(e)))?;
        executed.push(s);
    }
    let cur: String = client.query_one("SELECT current_user::text", &[]).map_err(pg_err)?.get(0);
    if p.owner != cur {
        let s = format!("ALTER {} {} OWNER TO {}", t.kw, t.ident, PG.quote_ident(&p.owner));
        client.batch_execute("SAVEPOINT ads_own").map_err(pg_err)?;
        match client.batch_execute(&s) {
            Ok(()) => {
                client.batch_execute("RELEASE SAVEPOINT ads_own").map_err(pg_err)?;
                executed.push(s);
            }
            Err(e) => {
                client.batch_execute("ROLLBACK TO SAVEPOINT ads_own").map_err(pg_err)?;
                notes.push(format!("owner menjadi {cur} (ALTER OWNER TO {} gagal: {})", p.owner, pg_err(e)));
            }
        }
    }
    Ok(())
}

pub fn save(c: &ConnConfig, spec: &SaveSpec, kind: &str) -> Result<SaveResult, String> {
    let body = single_statement(&spec.sql)?;
    let (obj, or_replace) = parse_header(&body)?;
    match (kind, obj) {
        ("VIEW", "VIEW" | "MATERIALIZED VIEW") | ("FUNCTION", "FUNCTION") | ("PROCEDURE", "PROCEDURE") => {}
        _ => return Err(format!("Definisi berisi CREATE {obj}, bukan {kind}.")),
    }
    let sql = if obj != "MATERIALIZED VIEW" && !or_replace { format!("{} OR REPLACE{}", &body[..6], &body[6..]) } else { body };
    let mut cl = pg::connect(c)?;
    cl.batch_execute(&format!("BEGIN; SET LOCAL search_path TO {}; SET LOCAL lock_timeout = '15s'", PG.quote_ident(&spec.db)))
        .map_err(pg_err)?;
    match save_in_tx(&mut cl, spec, kind, obj, &sql) {
        Ok(r) => {
            cl.batch_execute("COMMIT").map_err(pg_err)?;
            Ok(r)
        }
        Err(e) => {
            let _ = cl.batch_execute("ROLLBACK");
            Err(e)
        }
    }
}

fn save_in_tx(cl: &mut Client, spec: &SaveSpec, kind: &str, obj: &str, sql: &str) -> Result<SaveResult, String> {
    let views = kind == "VIEW";
    let schema = spec.db.as_str();
    let before = snapshot(cl, schema, views)?;
    let orig: Option<(u32, Snap)> = if spec.original.is_empty() {
        None
    } else {
        let found = before.iter().find(|(_, s)| s.name == spec.original && (views || s.kw == kind)).map(|(o, s)| (*o, s.clone()));
        Some(
            found
                .ok_or_else(|| format!("{kind} '{}' tidak ditemukan lagi di schema {schema} — muat ulang daftar objek.", spec.original))?,
        )
    };
    let orig_props = match &orig {
        Some((oid, _)) => Some(props(cl, *oid, views)?),
        None => None,
    };
    let reject = |e: postgres::Error| format!("Server menolak definisi (tidak ada yang berubah): {}", pg_err(e));
    let mut executed = Vec::new();
    let mut recreated = false;

    if obj == "MATERIALIZED VIEW" {
        if let Some((_, s)) = &orig {
            let d = format!("DROP {} {}", s.kw, s.ident);
            cl.batch_execute(&d)
                .map_err(|e| format!("{} lama tidak bisa dihapus untuk dibuat ulang (dipakai objek lain?): {}", s.kw, pg_err(e)))?;
            executed.push(d);
            recreated = true;
        }
        cl.batch_execute(sql).map_err(reject)?;
    } else {
        cl.batch_execute("SAVEPOINT ads_obj").map_err(pg_err)?;
        match cl.batch_execute(sql) {
            Ok(()) => cl.batch_execute("RELEASE SAVEPOINT ads_obj").map_err(pg_err)?,
            Err(e) => {
                // 42P16: kolom view berubah; 42P13: tipe kembalian/nama parameter berubah; 42809: jenis objek berbeda.
                let code = e.code().map(|c| c.code().to_string());
                let Some((_, s)) = orig.as_ref().filter(|_| matches!(code.as_deref(), Some("42P16" | "42P13" | "42809"))) else {
                    return Err(reject(e));
                };
                let first = pg_err(e);
                cl.batch_execute("ROLLBACK TO SAVEPOINT ads_obj").map_err(pg_err)?;
                let d = format!("DROP {} {}", s.kw, s.ident);
                cl.batch_execute(&d).map_err(|e2| {
                    format!(
                        "CREATE OR REPLACE ditolak ({first}) dan {} lama tidak bisa dihapus untuk dibuat ulang (dipakai objek lain?): {}. Tidak ada yang berubah.",
                        s.kw,
                        pg_err(e2)
                    )
                })?;
                executed.push(d);
                recreated = true;
                cl.batch_execute(sql).map_err(reject)?;
            }
        }
    }
    executed.push(sql.to_string());

    let after = snapshot(cl, schema, views)?;
    let changed: Vec<u32> = after.iter().filter(|(o, s)| !matches!(before.get(o), Some(b) if b.hash == s.hash)).map(|(o, _)| *o).collect();
    let target = match changed.as_slice() {
        [t] => *t,
        [] => {
            return Err(format!(
                "Tidak ada {kind} yang dibuat atau berubah di schema {schema}: definisi sama dengan yang tersimpan, atau objek dibuat di schema lain. Tidak ada yang disimpan."
            ))
        }
        _ => return Err("Lebih dari satu objek berubah — dibatalkan.".into()),
    };
    let orig_oid = orig.as_ref().map(|x| x.0);
    if let Some((_, s)) = before.iter().find(|(o, _)| !after.contains_key(o) && Some(**o) != orig_oid) {
        return Err(format!("{} '{}' ikut terhapus — dibatalkan.", s.kw, s.name));
    }
    let t = after[&target].clone();
    if before.contains_key(&target) && orig_oid != Some(target) {
        return Err(format!("Sudah ada {} '{}' — definisi ini akan menimpanya. Pilih nama lain (tidak ada yang disimpan).", t.kw, t.name));
    }
    let mut notes = Vec::new();
    if let (Some((ooid, os)), Some(p)) = (&orig, &orig_props) {
        if *ooid != target {
            if after.contains_key(ooid) {
                let d = format!("DROP {} {}", os.kw, os.ident);
                cl.batch_execute(&d).map_err(|e| {
                    format!(
                        "{} '{}' tidak bisa dihapus setelah diganti nama (dipakai objek lain?): {}. Tidak ada yang berubah.",
                        os.kw,
                        os.name,
                        pg_err(e)
                    )
                })?;
                executed.push(d);
            }
            carry_props(cl, p, &t, &mut executed, &mut notes)?;
        }
    }
    let mut message = if spec.original.is_empty() {
        format!("{} {} dibuat.", t.kw, t.name)
    } else if t.name != spec.original {
        format!("{} {} diganti menjadi {}.", t.kw, spec.original, t.name)
    } else {
        format!("{} {} diperbarui.", t.kw, t.name)
    };
    if recreated {
        message.push_str(" Dibuat ulang (DROP + CREATE) dalam satu transaksi; komentar, hak akses, dan owner dibawa.");
    }
    if !notes.is_empty() {
        message.push_str(&format!(" Catatan: {}.", notes.join("; ")));
    }
    Ok(SaveResult { name: t.name, executed, message })
}

/// Nama tanpa daftar argumen (`hitung(a integer)` → `hitung`).
pub(crate) fn bare_name(sig: &str) -> &str {
    sig.split_once('(').map(|x| x.0).unwrap_or(sig)
}

pub fn drop(c: &ConnConfig, schema: &str, kind: &str, name: &str, confirm: &str) -> Result<String, String> {
    if confirm != name && confirm != bare_name(name) {
        return Err(format!("Konfirmasi tidak cocok: ketik '{}' persis untuk melanjutkan.", bare_name(name)));
    }
    let mut cl = pg::connect(c)?;
    let snap = snapshot(&mut cl, schema, kind == "VIEW")?;
    let s = snap
        .values()
        .find(|s| s.name == name && (kind == "VIEW" || s.kw == kind))
        .ok_or_else(|| format!("{kind} {schema}.{name} tidak ditemukan."))?;
    let sql = format!("DROP {} {}", s.kw, s.ident);
    cl.batch_execute(&sql).map_err(|e| format!("Tidak dihapus: {}", pg_err(e)))?;
    Ok(sql)
}

struct Meta {
    r: Routine,
    params: Vec<Param>,
    /// `RETURNS record` tanpa parameter OUT: tidak bisa `SELECT * FROM` (butuh daftar kolom).
    record_scalar: bool,
}

fn meta(client: &mut Client, schema: &str, kind: &str, sig: &str) -> Result<Meta, String> {
    let r = routine(client, schema, kind, sig)?;
    let row = client
        .query_one(
            "SELECT COALESCE(p.proargmodes::text[], '{}'), COALESCE(p.proargnames, '{}'), \
             ARRAY(SELECT format_type(t, NULL) FROM unnest(COALESCE(p.proallargtypes, p.proargtypes::oid[])) WITH ORDINALITY u(t, i) ORDER BY i), \
             p.prorettype = 'record'::regtype AND p.proallargtypes IS NULL \
             FROM pg_proc p WHERE p.oid = $1",
            &[&r.oid],
        )
        .map_err(pg_err)?;
    let (modes, names, types): (Vec<String>, Vec<String>, Vec<String>) = (row.get(0), row.get(1), row.get(2));
    let params = types
        .into_iter()
        .enumerate()
        .map(|(i, dtype)| Param {
            pos: i as u32 + 1,
            mode: match modes.get(i).map(String::as_str) {
                Some("o" | "t") => "OUT",
                Some("b") => "INOUT",
                Some("v") => "VARIADIC",
                _ => "IN",
            }
            .into(),
            name: names.get(i).cloned().unwrap_or_default(),
            dtype,
        })
        .collect();
    Ok(Meta { r, params, record_scalar: row.get(3) })
}

pub fn params(c: &ConnConfig, schema: &str, kind: &str, sig: &str) -> Result<Vec<Param>, String> {
    Ok(meta(&mut pg::connect(c)?, schema, kind, sig)?.params)
}

/// Statement pemanggilan. Nilai selalu literal string yang di-cast ke tipe parameter (bukan ekspresi SQL),
/// sehingga hasilnya tepat satu statement. Butuh `standard_conforming_strings = on`.
pub(crate) fn build_call(
    schema: &str,
    name: &str,
    is_proc: bool,
    record_scalar: bool,
    params: &[Param],
    args: &[Option<String>],
) -> Result<String, String> {
    if args.len() != params.len() {
        return Err(format!(
            "Jumlah argumen ({}) tidak sama dengan jumlah parameter ({}). Muat ulang daftar parameter.",
            args.len(),
            params.len()
        ));
    }
    let lit = |a: &Option<String>, t: &str| match a {
        Some(v) => format!("{}::{t}", PG.quote_lit(v)),
        None => format!("NULL::{t}"),
    };
    let mut list = Vec::new();
    for (p, a) in params.iter().zip(args) {
        match p.mode.as_str() {
            "OUT" if is_proc => list.push(format!("NULL::{}", p.dtype)),
            "OUT" => {}
            "VARIADIC" => list.push(format!("VARIADIC {}", lit(a, &p.dtype))),
            _ => list.push(lit(a, &p.dtype)),
        }
    }
    let target = PG.fq(schema, name);
    let args = list.join(", ");
    Ok(if is_proc {
        format!("CALL {target}({args})")
    } else if record_scalar {
        format!("SELECT {target}({args}) AS {}", PG.quote_ident(name))
    } else {
        format!("SELECT * FROM {target}({args})")
    })
}

fn collect(msgs: Vec<SimpleQueryMessage>, max_rows: usize, r: &mut crate::query::StmtResult) {
    for m in msgs {
        match m {
            SimpleQueryMessage::RowDescription(cols) if r.columns.is_empty() => {
                r.columns = cols.iter().map(|c| c.name().to_string()).collect();
            }
            SimpleQueryMessage::Row(row) => {
                if r.columns.is_empty() {
                    r.columns = row.columns().iter().map(|c| c.name().to_string()).collect();
                }
                r.total_rows += 1;
                if r.rows.len() < max_rows {
                    r.rows.push((0..row.len()).map(|i| pg::format_pg_cell(row.get(i), 20_000).0).collect());
                }
            }
            SimpleQueryMessage::CommandComplete(n) => r.affected += n,
            _ => {}
        }
    }
    r.truncated = r.total_rows as usize > r.rows.len();
}

pub fn run(c: &ConnConfig, spec: &RoutineRunSpec, kind: &str) -> Result<RoutineRunResult, String> {
    let notices = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut cl = pg::connect_with_notices(c, notices.clone())?;
    let m = meta(&mut cl, &spec.db, kind, &spec.name)?;
    let call = build_call(&spec.db, &m.r.name, m.r.is_proc, m.record_scalar, &m.params, &spec.args)?;
    let mut out = RoutineRunResult { sql: format!("{call};"), ..Default::default() };
    let read = spec.mode == "read";
    if !read && !spec.confirmed {
        out.needs_confirm = true;
        return Ok(out);
    }
    let _guard = crate::query::claim(&spec.session)?;
    crate::query::track_pg(&spec.session, c, cl.cancel_token());
    cl.batch_execute(&format!("SET standard_conforming_strings = on; SET search_path TO {}", PG.quote_ident(&spec.db))).map_err(pg_err)?;
    // Baca saja: transaksi READ ONLY lalu ROLLBACK. COMMIT di dalam procedure ditolak server di dalam blok transaksi,
    // dan mode READ WRITE tidak bisa diaktifkan lagi setelah query berjalan.
    if read {
        cl.batch_execute("BEGIN TRANSACTION READ ONLY").map_err(pg_err)?;
    }
    let max_rows = if spec.max_rows == 0 { 1000 } else { spec.max_rows.min(50_000) };
    let mut r = crate::query::StmtResult {
        sql: crate::query::preview(&call),
        kind: if read { "read".into() } else { "write".into() },
        full_sql: call.clone(),
        edit_reason: Some("Hanya baca: hasil function/procedure tidak bisa diedit langsung.".into()),
        ..Default::default()
    };
    notices.lock().unwrap_or_else(|e| e.into_inner()).clear();
    let t0 = std::time::Instant::now();
    match cl.simple_query(&call) {
        Ok(msgs) => collect(msgs, max_rows, &mut r),
        Err(e) => r.error = Some(pg_err(e)),
    }
    r.ms = t0.elapsed().as_millis();
    if read {
        let _ = cl.batch_execute("ROLLBACK");
    }
    out.notices = std::mem::take(&mut *notices.lock().unwrap_or_else(|e| e.into_inner()));
    out.ms = r.ms;
    // CALL mengembalikan satu baris berisi nilai INOUT/OUT.
    if m.r.is_proc && r.error.is_none() && r.rows.len() == 1 && !r.columns.is_empty() {
        let row = r.rows.pop().unwrap_or_default();
        out.outs = std::mem::take(&mut r.columns).into_iter().zip(row).collect();
        r.total_rows = 0;
    }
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

    #[test]
    fn header_kinds() {
        assert_eq!(parse_header("CREATE VIEW v AS SELECT 1").unwrap(), ("VIEW", false));
        assert_eq!(parse_header("create or replace recursive view v(n) AS SELECT 1").unwrap(), ("VIEW", true));
        assert_eq!(parse_header("CREATE MATERIALIZED VIEW m AS SELECT 1").unwrap(), ("MATERIALIZED VIEW", false));
        assert_eq!(parse_header("CREATE OR REPLACE FUNCTION f(a int) RETURNS int").unwrap(), ("FUNCTION", true));
        assert_eq!(parse_header("CREATE PROCEDURE p() LANGUAGE sql AS $$ $$").unwrap(), ("PROCEDURE", false));
        assert!(parse_header("CREATE TEMP VIEW v AS SELECT 1").is_err());
        assert!(parse_header("CREATE OR REPLACE MATERIALIZED VIEW m AS SELECT 1").is_err());
        assert!(parse_header("CREATE TABLE t (id int)").is_err());
        assert!(parse_header("DROP VIEW v").is_err());
    }

    #[test]
    fn single_statement_only() {
        let f = "-- catatan\nCREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END; $$;";
        assert!(single_statement(f).unwrap().starts_with("CREATE FUNCTION f()"));
        assert!(single_statement("CREATE VIEW v AS SELECT 1; DROP TABLE t").is_err());
        assert!(single_statement("  ").is_err());
    }

    fn p(pos: u32, mode: &str, dtype: &str) -> Param {
        Param { pos, mode: mode.into(), name: format!("p{pos}"), dtype: dtype.into() }
    }

    #[test]
    fn build_call_pg() {
        let ps = [p(1, "IN", "integer"), p(2, "IN", "text"), p(3, "OUT", "integer")];
        let s = build_call("app", "hit\"ung", false, false, &ps, &[Some("5".into()), Some("O'Brien; DROP TABLE x".into()), None]).unwrap();
        assert_eq!(s, "SELECT * FROM \"app\".\"hit\"\"ung\"('5'::integer, 'O''Brien; DROP TABLE x'::text)");
        let s = build_call("app", "f", false, true, &[p(1, "VARIADIC", "integer[]")], &[Some("{1,2}".into())]).unwrap();
        assert_eq!(s, "SELECT \"app\".\"f\"(VARIADIC '{1,2}'::integer[]) AS \"f\"");
        let ps = [p(1, "IN", "integer"), p(2, "INOUT", "text"), p(3, "OUT", "integer")];
        let s = build_call("app", "sp", true, false, &ps, &[None, Some("x".into()), Some("diabaikan".into())]).unwrap();
        assert_eq!(s, "CALL \"app\".\"sp\"(NULL::integer, 'x'::text, NULL::integer)");
        assert!(build_call("app", "sp", true, false, &ps, &[None]).is_err());
        assert_eq!(bare_name("hitung(a integer, b text)"), "hitung");
        assert_eq!(bare_name("v_aktif"), "v_aktif");
    }
}
