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
    fn classify_system_processes() {
        assert!(is_system_process("system user", "Sleep"));
        assert!(is_system_process("event_scheduler", "Daemon"));
        assert!(is_system_process("repl", "Binlog Dump"));
        assert!(!is_system_process("app_user", "Query"));
        assert!(!is_system_process("root", "Sleep"));
    }
}
