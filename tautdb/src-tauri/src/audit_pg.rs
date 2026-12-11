//! Audit kompatibilitas sebelum upgrade versi PostgreSQL (mis. 13 → 17).
//!
//! Memeriksa: arah versi, ekstensi yang belum ada di tujuan, encoding/collation (index teks bisa rusak bila
//! collation berubah), tipe yang dihapus di versi baru, tabel tanpa primary key, tabel warisan/partisi/UNLOGGED,
//! large object, dan objek yang perlu perhatian saat Clone (tipe dasar bahasa C).

use crate::audit::{finish, AuditReport, DbSummary};
use crate::clone_pg;
use crate::driver::pg;
use crate::store::ConnConfig;
use crate::transfer::Issue;
use postgres::Client;
use std::collections::HashSet;

fn strings(c: &mut Client, sql: &str, schema: &str) -> Vec<Vec<String>> {
    c.query(sql, &[&schema])
        .map(|rows| {
            rows.into_iter()
                .map(|r| (0..r.len()).map(|i| r.try_get::<_, Option<String>>(i).ok().flatten().unwrap_or_default()).collect())
                .collect()
        })
        .unwrap_or_default()
}

fn count(c: &mut Client, sql: &str, schema: &str) -> u64 {
    c.query_one(sql, &[&schema]).map(|r| r.get::<_, i64>(0).max(0) as u64).unwrap_or(0)
}

pub(crate) fn run(sc: &ConnConfig, tc: Option<&ConnConfig>, dbs: &[String]) -> Result<AuditReport, String> {
    let mut src = pg::connect(sc)?;
    let source = pg::server_info(&mut src)?;
    let mut issues: Vec<Issue> = Vec::new();

    // ---------- Target, versi, ekstensi, encoding & collation ----------
    let mut tgt_client: Option<Client> = None;
    let target = match tc {
        Some(tc) => {
            if tc.engine_kind() != crate::driver::Engine::Postgres {
                return Err(tr!(
                    "Audit PostgreSQL hanya bisa dibandingkan dengan server PostgreSQL. Untuk lintas engine gunakan Transfer.",
                    "A PostgreSQL audit can only be compared with a PostgreSQL server. Use Transfer for cross-engine moves."
                ));
            }
            let mut t = pg::connect(tc)?;
            let ti = pg::server_info(&mut t)?;
            if (ti.major, ti.minor) < (source.major, source.minor) {
                issues.push(Issue::new(
                    "error",
                    "versi",
                    "server",
                    tr!(
                        "Versi tujuan {} lebih LAMA dari sumber {} — downgrade tidak didukung.",
                        "Target version {} is OLDER than source {} — downgrades are not supported.",
                        ti.version,
                        source.version
                    ),
                ));
            } else {
                issues.push(Issue::new("info", "versi", "server", format!("Upgrade {} -> {}.", source.version, ti.version)));
            }
            if ti.charset != source.charset {
                issues.push(Issue::new("warn", "encoding", "server", tr!("Encoding database berbeda: sumber {} → tujuan {}. Data non-ASCII bisa ditolak atau berubah; verifikasi hasil transfer.", "Database encoding differs: source {} → target {}. Non-ASCII data may be rejected or changed; verify the transfer result.", source.charset, ti.charset)));
            }
            if ti.collation != source.collation {
                issues.push(Issue::new("warn", "collation", "server", tr!("Collation database berbeda: sumber '{}' → tujuan '{}'. Urutan teks berubah: index teks dan constraint UNIQUE pada kolom teks bisa berperilaku lain; periksa hasil dan jalankan REINDEX bila perlu.", "Database collation differs: source '{}' → target '{}'. Text ordering changes: text indexes and UNIQUE constraints on text columns may behave differently; check the result and run REINDEX if needed.", source.collation, ti.collation)));
            }
            tgt_client = Some(t);
            Some(ti)
        }
        None => None,
    };

    // Ekstensi harus tersedia di tujuan.
    let exts: Vec<(String, String)> = src
        .query("SELECT extname::text, extversion::text FROM pg_extension WHERE extname <> 'plpgsql' ORDER BY 1", &[])
        .map(|rows| rows.into_iter().map(|r| (r.get(0), r.get(1))).collect())
        .unwrap_or_default();
    if !exts.is_empty() {
        match tgt_client.as_mut() {
            Some(t) => {
                let avail: HashSet<String> = t
                    .query("SELECT name::text FROM pg_available_extensions", &[])
                    .map(|rows| rows.into_iter().map(|r| r.get::<_, String>(0)).collect())
                    .unwrap_or_default();
                for (n, v) in &exts {
                    if !avail.contains(n) {
                        issues.push(Issue::new("error", "ekstensi", n, tr!("Ekstensi {n} {v} dipakai di sumber tetapi TIDAK tersedia di server tujuan. Pasang paketnya sebelum memindahkan data.", "Extension {n} {v} is used on the source but is NOT available on the target server. Install its package before moving data.")));
                    } else {
                        issues.push(Issue::new("info", "ekstensi", n, tr!("Ekstensi {n} {v}: tersedia di tujuan. Buat dengan CREATE EXTENSION di database tujuan sebelum Clone/Transfer; Clone tidak membuatnya.", "Extension {n} {v}: available on the target. Run CREATE EXTENSION in the target database before Clone/Transfer; Clone does not create it.")));
                    }
                }
            }
            None => {
                let list = exts.iter().map(|(n, v)| format!("{n} {v}")).collect::<Vec<_>>().join(", ");
                issues.push(Issue::new(
                    "info",
                    "ekstensi",
                    "server",
                    tr!(
                        "Ekstensi terpasang: {list}. Pastikan tersedia di server tujuan (pilih koneksi tujuan agar diperiksa otomatis).",
                        "Installed extensions: {list}. Make sure they exist on the target server (pick a target connection to check automatically)."
                    ),
                ));
            }
        }
    }
    let lo = src.query_one("SELECT count(*) FROM pg_largeobject_metadata", &[]).map(|r| r.get::<_, i64>(0)).unwrap_or(0);
    if lo > 0 {
        issues.push(Issue::new(
            "warn",
            "large_object",
            "server",
            tr!("{lo} large object (pg_largeobject) — tidak ikut Transfer. Clone menyalinnya (opsi Large object, OID dipertahankan); file .sql juga bisa memuatnya.", "{lo} large objects (pg_largeobject) — not included in Transfer. Clone copies them (Large object option, OIDs kept); .sql files can include them too."),
        ));
    }

    let schemas: Vec<String> = if dbs.is_empty() { pg::databases(&mut src)? } else { dbs.to_vec() };
    let mut summaries = Vec::new();

    for d in &schemas {
        let sch = d.as_str();
        // Tipe yang dihapus di PostgreSQL 12 (hanya mungkin ada bila sumber < 12).
        for r in strings(
            &mut src,
            "SELECT c.relname::text, a.attname::text, t.typname::text FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_type t ON t.oid = a.atttypid \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'm') AND a.attnum > 0 AND NOT a.attisdropped \
             AND t.typname IN ('abstime', 'reltime', 'tinterval')",
            sch,
        ) {
            issues.push(Issue::new(
                "error",
                "tipe_dihapus",
                &format!("{d}.{}.{}", r[0], r[1]),
                tr!(
                    "Tipe {} dihapus di PostgreSQL 12+. Ubah ke timestamptz/interval sebelum upgrade.",
                    "Type {} was removed in PostgreSQL 12+. Change it to timestamptz/interval before upgrading.",
                    r[2]
                ),
            ));
        }
        if source.major < 12 {
            for r in strings(
                &mut src,
                "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind = 'r' AND c.relhasoids",
                sch,
            ) {
                issues.push(Issue::new("error", "with_oids", &format!("{d}.{}", r[0]), tr!("Tabel WITH OIDS tidak didukung di PostgreSQL 12+. Jalankan ALTER TABLE ... SET WITHOUT OIDS.", "Tables WITH OIDS are not supported in PostgreSQL 12+. Run ALTER TABLE ... SET WITHOUT OIDS.")));
            }
        }

        // Tabel tanpa primary key.
        for r in strings(
            &mut src,
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind = 'r' AND NOT c.relispartition \
             AND NOT EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = c.oid AND i.indisprimary) ORDER BY 1",
            sch,
        ) {
            issues.push(Issue::new(
                "warn",
                "primary_key",
                &format!("{d}.{}", r[0]),
                tr!(
                    "Tidak punya PRIMARY KEY — verifikasi & UPSERT kurang presisi, replikasi logis butuh REPLICA IDENTITY.",
                    "No PRIMARY KEY — verification and UPSERT are less precise; logical replication needs REPLICA IDENTITY."
                ),
            ));
        }
        // Pewarisan tabel (bukan partisi): Clone menyalin kolom turunan tanpa relasi pewarisan.
        for r in strings(
            &mut src,
            "SELECT c.relname::text FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND NOT c.relispartition ORDER BY 1",
            sch,
        ) {
            issues.push(Issue::new("warn", "pewarisan", &format!("{d}.{}", r[0]), tr!("Tabel memakai pewarisan (INHERITS). Clone menyalin kolomnya sebagai tabel biasa tanpa relasi pewarisan.", "The table uses inheritance (INHERITS). Clone copies its columns as a plain table without the inheritance link.")));
        }
        for r in strings(
            &mut src,
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind = 'r' AND c.relpersistence = 'u' ORDER BY 1",
            sch,
        ) {
            issues.push(Issue::new("info", "unlogged", &format!("{d}.{}", r[0]), tr!("Tabel UNLOGGED: di tujuan dibuat sebagai tabel biasa (logged).", "UNLOGGED table: created on the target as a regular (logged) table.")));
        }
        for r in strings(
            &mut src,
            "SELECT c.relname::text, string_agg(a.attname::text, ', ') FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind = 'r' AND a.attnum > 0 AND NOT a.attisdropped AND a.attidentity = 'a' GROUP BY 1 ORDER BY 1",
            sch,
        ) {
            issues.push(Issue::new("info", "identity", &format!("{d}.{}", r[0]), tr!("Kolom {} GENERATED ALWAYS: di tujuan menjadi GENERATED BY DEFAULT agar data bisa disalin.", "Column {} GENERATED ALWAYS: becomes GENERATED BY DEFAULT on the target so data can be copied.", r[1])));
        }
        let acl = count(
            &mut src,
            "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm') AND c.relacl IS NOT NULL",
            sch,
        );
        if acl > 0 {
            issues.push(Issue::new(
                "info",
                "hak_akses",
                d,
                tr!(
                    "{acl} objek punya hak akses (GRANT) khusus. Clone menyalin GRANT dan (opsi Owner) owner untuk role yang sudah ada di tujuan; buat role-nya dulu di server tujuan.",
                    "{acl} objects have custom privileges (GRANT). Clone copies GRANTs and (Owner option) owners for roles that already exist on the target; create those roles on the target server first."
                ),
            ));
        }
        // Apa yang tidak disalin Clone.
        issues.extend(clone_pg::unsupported(&mut src, sch));

        let tables = count(&mut src, "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind = 'r' AND NOT c.relispartition", sch);
        let views = count(&mut src, "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ('v', 'm')", sch);
        let routines = count(
            &mut src,
            "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1 AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e')",
            sch,
        );
        let triggers = count(
            &mut src,
            "SELECT count(*) FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND NOT t.tgisinternal",
            sch,
        );
        let rows_estimate = count(&mut src, "SELECT COALESCE(sum(GREATEST(c.reltuples, 0)), 0)::bigint FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind = 'r'", sch);
        let size_bytes = count(&mut src, "SELECT COALESCE(sum(pg_total_relation_size(c.oid)), 0)::bigint FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind = 'r'", sch);
        if views > 0 {
            issues.push(Issue::new(
                "info",
                "objek",
                d,
                tr!(
                    "{views} view/materialized view — centang 'Salin view' di Clone Database agar ikut dipindah.",
                    "{views} views/materialized views — tick 'Copy views' in Clone Database to move them too."
                ),
            ));
        }
        summaries.push(DbSummary {
            name: d.clone(),
            tables,
            views,
            routines,
            triggers,
            events: 0,
            rows_estimate,
            size_bytes,
            engines: vec![("PostgreSQL".into(), tables)],
        });
    }
    Ok(finish(source, target, summaries, issues))
}
