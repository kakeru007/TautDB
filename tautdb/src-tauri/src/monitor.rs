//! Monitor Server (Process List): melihat koneksi & query aktif (`SHOW FULL PROCESSLIST`),
//! statistik beban server (`SHOW GLOBAL STATUS`), serta menghentikan query lambat (`KILL QUERY` / `KILL CONNECTION`).

use crate::db::{self, row_strings, vu};
use crate::store;
use mysql::prelude::*;
use mysql::Row;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
pub struct ProcessRow {
    pub id: u64,
    pub user: String,
    pub host: String,
    pub db: String,
    pub command: String,
    pub time: u64,
    pub state: String,
    pub info: String,
    pub is_self: bool,
    pub is_system: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ServerStats {
    pub threads_connected: u64,
    pub threads_running: u64,
    pub questions: u64,
    pub slow_queries: u64,
    pub uptime_s: u64,
    pub row_lock_waits: u64,
    pub max_connections: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MonitorSnapshot {
    pub version: String,
    pub server_time: String,
    pub stats: ServerStats,
    pub processes: Vec<ProcessRow>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct KillReq {
    pub conn_id: String,
    pub process_id: u64,
    /// "query" | "connection"
    pub mode: String,
}

pub fn is_system_process(user: &str, command: &str) -> bool {
    let u = user.trim().to_ascii_lowercase();
    let c = command.trim().to_ascii_lowercase();
    matches!(u.as_str(), "system user" | "event_scheduler" | "rdsadmin")
        || matches!(c.as_str(), "daemon" | "binlog dump" | "binlog dump gtid" | "connect" | "connect out")
}

pub fn build_kill_sql(process_id: u64, mode: &str, self_id: u64) -> Result<String, String> {
    if process_id == 0 {
        return Err("ID proses tidak valid.".into());
    }
    if process_id == self_id {
        return Err("Tidak boleh menghentikan sesi monitor sendiri.".into());
    }
    match mode {
        "query" => Ok(format!("KILL QUERY {process_id}")),
        "connection" => Ok(format!("KILL CONNECTION {process_id}")),
        other => Err(format!("Mode penghentian '{other}' tidak dikenal.")),
    }
}

fn truncate_sql(s: String, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s;
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

pub fn snapshot(conn_id: &str) -> Result<MonitorSnapshot, String> {
    let c = store::get(conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        return snapshot_pg(&c);
    }
    crate::driver::require_mysql_family(&c, "Monitor Server")?;
    let mut conn = db::pooled(&c)?;
    let self_id = conn.connection_id() as u64;

    let proc_rows: Vec<Row> = conn.query("SHOW FULL PROCESSLIST").map_err(db::err)?;
    let mut processes: Vec<ProcessRow> = Vec::with_capacity(proc_rows.len());
    for r in &proc_rows {
        let s = row_strings(r);
        let id = s.first().and_then(|x| x.as_deref()).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        let user = s.get(1).and_then(|x| x.clone()).unwrap_or_default();
        let host = s.get(2).and_then(|x| x.clone()).unwrap_or_default();
        let db_name = s.get(3).and_then(|x| x.clone()).unwrap_or_default();
        let command = s.get(4).and_then(|x| x.clone()).unwrap_or_default();
        let time = s.get(5).and_then(|x| x.as_deref()).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        let state = s.get(6).and_then(|x| x.clone()).unwrap_or_default();
        let info = truncate_sql(s.get(7).and_then(|x| x.clone()).unwrap_or_default(), 4000);
        let is_system = is_system_process(&user, &command);
        processes.push(ProcessRow { id, user, host, db: db_name, command, time, state, info, is_self: id == self_id, is_system });
    }

    processes.sort_by(|a, b| {
        let a_sleep = a.command.eq_ignore_ascii_case("Sleep");
        let b_sleep = b.command.eq_ignore_ascii_case("Sleep");
        a_sleep.cmp(&b_sleep).then_with(|| b.time.cmp(&a.time)).then_with(|| a.id.cmp(&b.id))
    });

    let mut stats = ServerStats::default();
    let status_rows: Vec<Row> = conn
        .query(
            "SHOW GLOBAL STATUS WHERE Variable_name IN \
             ('Threads_connected','Threads_running','Questions','Slow_queries','Uptime','Innodb_row_lock_current_waits')",
        )
        .unwrap_or_default();
    for r in &status_rows {
        let s = row_strings(r);
        let key = s.first().and_then(|x| x.as_deref()).unwrap_or("");
        let val = r.as_ref(1).map(vu).unwrap_or(0);
        match key {
            "Threads_connected" => stats.threads_connected = val,
            "Threads_running" => stats.threads_running = val,
            "Questions" => stats.questions = val,
            "Slow_queries" => stats.slow_queries = val,
            "Uptime" => stats.uptime_s = val,
            "Innodb_row_lock_current_waits" => stats.row_lock_waits = val,
            _ => {}
        }
    }

    let meta: Option<Row> = conn.query_first("SELECT VERSION(), @@max_connections, CAST(NOW() AS CHAR)").unwrap_or(None);
    let (version, server_time) = if let Some(m) = meta {
        let s = row_strings(&m);
        stats.max_connections = m.as_ref(1).map(vu).unwrap_or(0);
        (s.first().and_then(|x| x.clone()).unwrap_or_default(), s.get(2).and_then(|x| x.clone()).unwrap_or_default())
    } else {
        (String::new(), String::new())
    };

    Ok(MonitorSnapshot { version, server_time, stats, processes })
}

pub fn kill(req: &KillReq) -> Result<String, String> {
    let c = store::get(&req.conn_id)?;
    if c.engine_kind() == crate::driver::Engine::Postgres {
        return kill_pg(&c, req);
    }
    crate::driver::require_mysql_family(&c, "Monitor Server")?;
    let mut conn = db::pooled(&c)?;
    let self_id = conn.connection_id() as u64;
    let sql = build_kill_sql(req.process_id, &req.mode, self_id)?;
    conn.query_drop(&sql).map_err(db::err)?;
    Ok(match req.mode.as_str() {
        "query" => format!("Query pada proses #{} berhasil dihentikan.", req.process_id),
        _ => format!("Koneksi proses #{} berhasil diputus.", req.process_id),
    })
}

// ------------------------------------------------------------------ PostgreSQL

/// Proses non-klien (autovacuum, WAL writer, dsb.) ditandai sistem agar tidak ikut terhapus tanpa sengaja.
pub fn is_system_pg_backend(backend_type: &str) -> bool {
    let b = backend_type.trim();
    !b.is_empty() && !b.eq_ignore_ascii_case("client backend")
}

/// Samakan state PostgreSQL dengan kolom "Command" milik tampilan (idle → Sleep agar diurutkan terakhir).
pub fn pg_command_for_state(state: &str) -> &'static str {
    match state.trim() {
        "idle" | "" => "Sleep",
        _ => "Query",
    }
}

pub fn build_pg_kill_sql(process_id: u64, mode: &str, self_id: u64) -> Result<&'static str, String> {
    if process_id == 0 || process_id > i32::MAX as u64 {
        return Err("ID proses tidak valid.".into());
    }
    if process_id == self_id {
        return Err("Tidak boleh menghentikan sesi monitor sendiri.".into());
    }
    match mode {
        "query" => Ok("SELECT pg_cancel_backend($1)"),
        "connection" => Ok("SELECT pg_terminate_backend($1)"),
        other => Err(format!("Mode penghentian '{other}' tidak dikenal.")),
    }
}

fn snapshot_pg(c: &store::ConnConfig) -> Result<MonitorSnapshot, String> {
    use crate::driver::pg;
    let mut client = pg::connect(c)?;
    let self_id: i32 = client.query_one("SELECT pg_backend_pid()", &[]).map_err(pg::pg_err)?.get(0);

    let rows = client
        .query(
            "SELECT pid, COALESCE(usename, '')::text, COALESCE(client_addr::text, 'local'), COALESCE(datname, '')::text, \
             COALESCE(state, '')::text, \
             COALESCE(EXTRACT(EPOCH FROM (now() - COALESCE(query_start, backend_start)))::bigint, 0), \
             COALESCE(wait_event_type || ':' || wait_event, '')::text, COALESCE(query, '')::text, \
             COALESCE(backend_type, '')::text \
             FROM pg_stat_activity",
            &[],
        )
        .map_err(pg::pg_err)?;
    let mut processes: Vec<ProcessRow> = rows
        .iter()
        .map(|r| {
            let id: i32 = r.get(0);
            let state: String = r.get(4);
            let time: i64 = r.get(5);
            let wait: String = r.get(6);
            let backend: String = r.get(8);
            ProcessRow {
                id: id.max(0) as u64,
                user: r.get(1),
                host: r.get(2),
                db: r.get(3),
                command: pg_command_for_state(&state).into(),
                time: time.max(0) as u64,
                state: if wait.is_empty() { state } else { format!("{state} ({wait})") },
                info: truncate_sql(r.get(7), 4000),
                is_self: id == self_id,
                is_system: is_system_pg_backend(&backend),
            }
        })
        .collect();
    processes.sort_by(|a, b| {
        let a_sleep = a.command == "Sleep";
        let b_sleep = b.command == "Sleep";
        a_sleep.cmp(&b_sleep).then_with(|| b.time.cmp(&a.time)).then_with(|| a.id.cmp(&b.id))
    });

    let m = client
        .query_one(
            "SELECT (SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend'), \
             (SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend' AND state = 'active'), \
             COALESCE((SELECT sum(xact_commit + xact_rollback) FROM pg_stat_database), 0)::bigint, \
             COALESCE(EXTRACT(EPOCH FROM now() - pg_postmaster_start_time())::bigint, 0), \
             (SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock'), \
             current_setting('max_connections')::bigint, version()::text, \
             to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')",
            &[],
        )
        .map_err(pg::pg_err)?;
    let n = |i: usize| m.get::<_, i64>(i).max(0) as u64;
    let stats = ServerStats {
        threads_connected: n(0),
        threads_running: n(1),
        questions: n(2),
        slow_queries: 0,
        uptime_s: n(3),
        row_lock_waits: n(4),
        max_connections: n(5),
    };
    Ok(MonitorSnapshot { version: m.get(6), server_time: m.get(7), stats, processes })
}

fn kill_pg(c: &store::ConnConfig, req: &KillReq) -> Result<String, String> {
    use crate::driver::pg;
    let mut client = pg::connect(c)?;
    let self_id: i32 = client.query_one("SELECT pg_backend_pid()", &[]).map_err(pg::pg_err)?.get(0);
    let sql = build_pg_kill_sql(req.process_id, &req.mode, self_id as u64)?;
    let ok: bool = client.query_one(sql, &[&(req.process_id as i32)]).map_err(pg::pg_err)?.get(0);
    if !ok {
        return Err(format!("Proses #{} tidak ditemukan atau tidak boleh dihentikan oleh user ini.", req.process_id));
    }
    Ok(match req.mode.as_str() {
        "query" => format!("Query pada proses #{} berhasil dibatalkan.", req.process_id),
        _ => format!("Koneksi proses #{} berhasil diputus.", req.process_id),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_kill_sql_validates_id_self_and_mode() {
        assert_eq!(build_kill_sql(42, "query", 99).unwrap(), "KILL QUERY 42");
        assert_eq!(build_kill_sql(42, "connection", 99).unwrap(), "KILL CONNECTION 42");
        assert!(build_kill_sql(0, "query", 99).is_err());
        assert!(build_kill_sql(99, "query", 99).unwrap_err().contains("monitor sendiri"));
        assert!(build_kill_sql(42, "drop", 99).is_err());
    }

    #[test]
    fn postgres_kill_sql_and_state_mapping() {
        assert_eq!(build_pg_kill_sql(42, "query", 99).unwrap(), "SELECT pg_cancel_backend($1)");
        assert_eq!(build_pg_kill_sql(42, "connection", 99).unwrap(), "SELECT pg_terminate_backend($1)");
        assert!(build_pg_kill_sql(0, "query", 99).is_err());
        assert!(build_pg_kill_sql(u64::MAX, "query", 99).is_err());
        assert!(build_pg_kill_sql(99, "query", 99).unwrap_err().contains("monitor sendiri"));
        assert!(build_pg_kill_sql(42, "drop", 99).is_err());
        assert_eq!(pg_command_for_state("idle"), "Sleep");
        assert_eq!(pg_command_for_state("active"), "Query");
        assert_eq!(pg_command_for_state("idle in transaction"), "Query");
        assert!(is_system_pg_backend("autovacuum worker"));
        assert!(!is_system_pg_backend("client backend"));
        assert!(!is_system_pg_backend(""));
    }

    #[test]
    fn classify_system_processes() {
        assert!(is_system_process("system user", "Sleep"));
        assert!(is_system_process("event_scheduler", "Daemon"));
        assert!(is_system_process("repl", "Binlog Dump"));
        assert!(!is_system_process("app_user", "Query"));
        assert!(!is_system_process("root", "Sleep"));
    }
}
