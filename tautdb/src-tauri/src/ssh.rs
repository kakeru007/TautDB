//! Manajer SSH Tunnel berbasis `/usr/bin/ssh` bawaan OS (local port forwarding).
//! Memberikan endpoint loopback (`127.0.0.1:<local_port>`) yang transparan untuk MariaDB, MySQL, dan PostgreSQL.

use crate::driver::Engine;
use crate::store::ConnConfig;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

struct ActiveTunnel {
    fingerprint: String,
    local_port: u16,
    child: Child,
    _stderr_thread: Option<JoinHandle<()>>,
}

impl Drop for ActiveTunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct AskpassFile(PathBuf);

impl Drop for AskpassFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn tunnels() -> &'static Mutex<HashMap<String, ActiveTunnel>> {
    static T: OnceLock<Mutex<HashMap<String, ActiveTunnel>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(trimmed));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn check_token_safe(val: &str, label: &str) -> Result<(), String> {
    let t = val.trim();
    if t.is_empty() {
        return Err(format!("{label} wajib diisi."));
    }
    if t.starts_with('-') {
        return Err(format!("{label} tidak boleh diawali karakter '-'."));
    }
    if t.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(format!("{label} tidak boleh mengandung spasi atau karakter kontrol."));
    }
    Ok(())
}

pub fn validate_ssh(c: &ConnConfig) -> Result<(), String> {
    if !c.ssh_enabled {
        return Ok(());
    }
    if c.engine_kind() == Engine::Sqlite {
        return Err("SQLite adalah file lokal dan tidak memakai SSH Tunnel.".into());
    }
    check_token_safe(&c.ssh_host, "Host SSH")?;
    check_token_safe(&c.ssh_user, "User SSH")?;
    check_token_safe(&c.host, "Host database tujuan")?;

    let auth = match c.ssh_auth.trim() {
        "" | "key" => "key",
        "password" => "password",
        "agent" => "agent",
        other => return Err(format!("Mode autentikasi SSH '{other}' tidak dikenal.")),
    };
    match c.ssh_strict_host.trim() {
        "" | "accept-new" | "yes" | "no" => {}
        other => return Err(format!("Mode host key SSH '{other}' tidak dikenal.")),
    }
    if auth == "key" {
        let kp = c.ssh_key_path.trim();
        if kp.is_empty() {
            return Err("Path Private Key SSH wajib diisi untuk mode SSH Key.".into());
        }
        let expanded = expand_tilde(kp);
        if !expanded.is_file() {
            return Err(format!("File Private Key SSH tidak ditemukan: {}", expanded.display()));
        }
    }
    Ok(())
}

pub fn build_ssh_args(c: &ConnConfig, local_port: u16) -> Result<Vec<String>, String> {
    validate_ssh(c)?;
    let target_host = c.host.trim();
    let wrapped_target =
        if target_host.contains(':') && !target_host.starts_with('[') { format!("[{target_host}]") } else { target_host.to_string() };
    let forward = format!("127.0.0.1:{local_port}:{wrapped_target}:{}", c.effective_port());
    let ssh_port = c.ssh_effective_port().to_string();
    let strict_host = c.ssh_effective_strict_host().to_string();

    let mut args = vec![
        "-N".into(),
        "-T".into(),
        "-p".into(),
        ssh_port,
        "-L".into(),
        forward,
        "-o".into(),
        "ExitOnForwardFailure=yes".into(),
        "-o".into(),
        "ServerAliveInterval=30".into(),
        "-o".into(),
        "ServerAliveCountMax=3".into(),
        "-o".into(),
        "ConnectTimeout=10".into(),
        "-o".into(),
        format!("StrictHostKeyChecking={strict_host}"),
    ];

    match c.ssh_effective_auth() {
        "agent" => {
            args.push("-o".into());
            args.push("BatchMode=yes".into());
        }
        "key" => {
            let expanded = expand_tilde(&c.ssh_key_path);
            args.push("-i".into());
            args.push(expanded.to_string_lossy().into_owned());
            args.push("-o".into());
            args.push("IdentitiesOnly=yes".into());
            if c.ssh_pass.is_empty() {
                args.push("-o".into());
                args.push("BatchMode=yes".into());
            }
        }
        "password" => {
            args.push("-o".into());
            args.push("PreferredAuthentications=password,keyboard-interactive".into());
            args.push("-o".into());
            args.push("PubkeyAuthentication=no".into());
            args.push("-o".into());
            args.push("NumberOfPasswordPrompts=1".into());
        }
        _ => {}
    }

    args.push("--".into());
    args.push(format!("{}@{}", c.ssh_user.trim(), c.ssh_host.trim()));
    Ok(args)
}

fn ssh_binary() -> &'static str {
    #[cfg(windows)]
    {
        if Path::new(r"C:\Windows\System32\OpenSSH\ssh.exe").is_file() {
            r"C:\Windows\System32\OpenSSH\ssh.exe"
        } else {
            "ssh.exe"
        }
    }
    #[cfg(not(windows))]
    {
        if Path::new("/usr/bin/ssh").is_file() {
            "/usr/bin/ssh"
        } else {
            "ssh"
        }
    }
}

/// Helper SSH_ASKPASS untuk Windows. Password dibaca PowerShell dari environment (`$env:`), bukan
/// diekspansi oleh cmd.exe, sehingga karakter `& | < > ^ %` tidak ditafsirkan sebagai perintah.
/// Output dipaksa UTF-8 tanpa BOM agar password non-ASCII tidak rusak oleh code page konsol.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const WIN_ASKPASS_CMD: &str = "@\"%SystemRoot%\\System32\\WindowsPowerShell\\v1.0\\powershell.exe\" -NoProfile -NonInteractive -Command \"[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false; [Console]::Out.Write($env:TAUTDB_SSH_SECRET)\"\r\n";

fn create_askpass_script() -> Result<AskpassFile, String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    #[cfg(windows)]
    let path = std::env::temp_dir().join(format!("tautdb_askpass_{}_{n}.cmd", std::process::id()));
    #[cfg(not(windows))]
    let path = std::env::temp_dir().join(format!("tautdb_askpass_{}_{n}.sh", std::process::id()));

    #[cfg(windows)]
    fs::write(&path, WIN_ASKPASS_CMD).map_err(|e| format!("Gagal membuat helper SSH_ASKPASS: {e}"))?;
    #[cfg(not(windows))]
    {
        fs::write(&path, "#!/bin/sh\nprintf '%s\\n' \"$TAUTDB_SSH_SECRET\"\n")
            .map_err(|e| format!("Gagal membuat helper SSH_ASKPASS: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).map_err(|e| format!("Gagal mengatur izin SSH_ASKPASS: {e}"))?;
        }
    }
    Ok(AskpassFile(path))
}

fn tunnel_fingerprint(c: &ConnConfig) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}",
        c.ssh_host.trim(),
        c.ssh_effective_port(),
        c.ssh_user.trim(),
        c.ssh_effective_auth(),
        c.ssh_key_path.trim(),
        c.ssh_effective_strict_host(),
        c.ssh_pass,
        c.host.trim(),
        c.effective_port()
    )
}

fn spawn_tunnel(c: &ConnConfig, fp: String) -> Result<ActiveTunnel, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Gagal mengalokasikan port lokal SSH tunnel: {e}"))?;
    let local_port = listener.local_addr().map_err(|e| format!("Gagal membaca port lokal SSH tunnel: {e}"))?.port();
    drop(listener);

    let args = build_ssh_args(c, local_port)?;
    let mut cmd = crate::bg_cmd(ssh_binary());
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());

    let needs_askpass = !c.ssh_pass.is_empty() && matches!(c.ssh_effective_auth(), "password" | "key");
    let _askpass_guard = if needs_askpass {
        let script = create_askpass_script()?;
        cmd.env("SSH_ASKPASS", &script.0).env("SSH_ASKPASS_REQUIRE", "force").env("DISPLAY", "none").env("TAUTDB_SSH_SECRET", &c.ssh_pass);
        Some(script)
    } else {
        None
    };

    let mut child = cmd.spawn().map_err(|e| format!("Gagal menjalankan OpenSSH ({}): {e}", ssh_binary()))?;
    let stderr_buf = Arc::new(Mutex::new(String::new()));
    let stderr_thread = child.stderr.take().map(|mut pipe| {
        let buf = Arc::clone(&stderr_buf);
        thread::spawn(move || {
            let mut chunk = [0u8; 1024];
            while let Ok(n) = pipe.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&chunk[..n]);
                let mut g = buf.lock().unwrap_or_else(|e| e.into_inner());
                if g.len() < 8192 {
                    let remain = 8192 - g.len();
                    g.push_str(&text.chars().take(remain).collect::<String>());
                }
            }
        })
    });

    let addr: std::net::SocketAddr = ([127, 0, 0, 1], local_port).into();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            thread::sleep(Duration::from_millis(30));
            let err = stderr_buf.lock().unwrap_or_else(|e| e.into_inner()).trim().to_string();
            let detail = if err.is_empty() { format!("exit code {status}") } else { err };
            return Err(format!("SSH Tunnel ke {}@{} gagal: {detail}", c.ssh_user.trim(), c.ssh_host.trim()));
        }
        if let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(120)) {
            drop(stream);
            return Ok(ActiveTunnel { fingerprint: fp, local_port, child, _stderr_thread: stderr_thread });
        }
        thread::sleep(Duration::from_millis(40));
    }

    let _ = child.kill();
    let _ = child.wait();
    let err = stderr_buf.lock().unwrap_or_else(|e| e.into_inner()).trim().to_string();
    let suffix = if err.is_empty() { String::new() } else { format!("\n{err}") };
    Err(format!(
        "Waktu habis (10 detik) saat membuka SSH Tunnel ke {}@{}:{}.{suffix}",
        c.ssh_user.trim(),
        c.ssh_host.trim(),
        c.ssh_effective_port()
    ))
}

/// Jika koneksi memakai SSH Tunnel, buka atau pakai ulang tunnel loopback lalu kembalikan salinan `ConnConfig`
/// dengan `host = "127.0.0.1"` dan `port = <local_port>`.
pub fn resolve_endpoint(c: &ConnConfig) -> Result<ConnConfig, String> {
    if !c.ssh_enabled || c.engine_kind() == Engine::Sqlite {
        return Ok(c.clone());
    }
    validate_ssh(c)?;
    let key = if c.id.is_empty() { "__test__".to_string() } else { c.id.clone() };
    let fp = tunnel_fingerprint(c);

    let mut map = tunnels().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(tun) = map.get_mut(&key) {
        if tun.fingerprint == fp {
            if let Ok(None) = tun.child.try_wait() {
                let mut eff = c.clone();
                eff.host = "127.0.0.1".into();
                eff.port = tun.local_port;
                return Ok(eff);
            }
        }
        map.remove(&key);
    }

    let tun = spawn_tunnel(c, fp)?;
    let local_port = tun.local_port;
    map.insert(key, tun);

    let mut eff = c.clone();
    eff.host = "127.0.0.1".into();
    eff.port = local_port;
    Ok(eff)
}

pub fn close_tunnel(id: &str) {
    tunnels().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
}

pub fn close_all() {
    tunnels().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_ssh_conn() -> ConnConfig {
        ConnConfig {
            id: "c1".into(),
            name: "Prod DB".into(),
            engine: "mariadb".into(),
            host: "10.0.1.50".into(),
            port: 3306,
            user: "app".into(),
            ssh_enabled: true,
            ssh_host: "bastion.example.com".into(),
            ssh_port: 2222,
            ssh_user: "deploy".into(),
            ssh_auth: "agent".into(),
            ..Default::default()
        }
    }

    #[test]
    fn validate_ssh_rejects_missing_and_flag_injection() {
        let mut c = base_ssh_conn();
        c.engine = "sqlite".into();
        assert!(validate_ssh(&c).unwrap_err().contains("SQLite"));

        c = base_ssh_conn();
        c.ssh_host = "-oProxyCommand=evil".into();
        assert!(validate_ssh(&c).unwrap_err().contains("'-'"));

        c = base_ssh_conn();
        c.ssh_user = "bad user".into();
        assert!(validate_ssh(&c).unwrap_err().contains("spasi"));

        c = base_ssh_conn();
        c.ssh_auth = "key".into();
        c.ssh_key_path = String::new();
        assert!(validate_ssh(&c).unwrap_err().contains("Private Key"));

        c.ssh_key_path = "/definitely/nonexistent/tautdb_key_xyz".into();
        assert!(validate_ssh(&c).unwrap_err().contains("tidak ditemukan"));
    }

    #[test]
    fn build_ssh_args_modes_and_ipv6() {
        let mut c = base_ssh_conn();
        c.host = "fd00::10".into();
        c.port = 5432;
        c.engine = "postgres".into();
        let args = build_ssh_args(&c, 45123).unwrap();
        assert!(args.windows(2).any(|w| w == ["-L", "127.0.0.1:45123:[fd00::10]:5432"]));
        assert!(args.windows(2).any(|w| w == ["-p", "2222"]));
        assert!(args.windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
        assert_eq!(&args[args.len() - 2..], ["--", "deploy@bastion.example.com"]);

        c.ssh_auth = "password".into();
        c.host = "db.internal".into();
        let pw_args = build_ssh_args(&c, 45124).unwrap();
        assert!(pw_args.windows(2).any(|w| w == ["-o", "PubkeyAuthentication=no"]));
        assert!(pw_args.windows(2).any(|w| w == ["-o", "PreferredAuthentications=password,keyboard-interactive"]));
    }

    #[test]
    fn resolve_endpoint_passthrough_when_disabled_or_sqlite() {
        let mut c = base_ssh_conn();
        c.ssh_enabled = false;
        let off = resolve_endpoint(&c).unwrap();
        assert_eq!(off.host, "10.0.1.50");
        assert_eq!(off.port, 3306);

        c.engine = "sqlite".into();
        c.host = "/tmp/test.sqlite".into();
        let sq = resolve_endpoint(&c).unwrap();
        assert_eq!(sq.host, "/tmp/test.sqlite");
    }

    #[test]
    fn windows_askpass_script_is_injection_safe() {
        assert!(WIN_ASKPASS_CMD.contains("[Console]::Out.Write($env:TAUTDB_SSH_SECRET)"));
        assert!(!WIN_ASKPASS_CMD.contains("%TAUTDB_SSH_SECRET%"));
        assert!(!WIN_ASKPASS_CMD.contains("echo "));
        assert!(WIN_ASKPASS_CMD.contains("UTF8Encoding $false"), "output harus UTF-8 tanpa BOM");
        // Satu-satunya `%…%` yang boleh diekspansi cmd.exe adalah %SystemRoot%.
        assert_eq!(WIN_ASKPASS_CMD.matches('%').count(), 2);
    }
}
