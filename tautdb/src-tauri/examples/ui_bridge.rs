//! Bridge HTTP KHUSUS PENGUJIAN UI (tidak ikut ter-bundle ke aplikasi).
//! Menyajikan ../ui lewat http://127.0.0.1:PORT dan meneruskan invoke() ke backend asli.
//! Password hanya di memori (ADS_MEMORY_SECRETS=1), data di folder temp.
//!   cargo run --example ui_bridge -- 1430

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(15);

const SHIM: &str = r#"<script>
window.__TAURI__ = {
  core: {
    invoke: async (cmd, args) => {
      const target = cmd === 'call' ? args.cmd : cmd;
      const body = cmd === 'call' ? (args.args || {}) : (args || {});
      const r = await fetch('/invoke/' + target, { method: 'POST', body: JSON.stringify(body) });
      const j = await r.json();
      if (j.ok) return j.value;
      throw j.error;
    }
  },
  event: {
    listen: async (name, cb) => {
      setInterval(async () => {
        try { const r = await fetch('/events'); (await r.json()).forEach((p) => cb({ payload: p })); } catch (e) {}
      }, 120);
      return () => {};
    }
  }
};
</script>"#;

struct HttpRequest {
    method: String,
    target: String,
    host: Option<String>,
    origin: Option<String>,
    body: Vec<u8>,
}

enum ParseError {
    Empty,
    BadRequest(&'static str),
    PayloadTooLarge,
}

fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest, ParseError> {
    let mut reader = BufReader::new(stream);
    let mut raw_head = Vec::with_capacity(1024);
    let mut header_done = false;
    while raw_head.len() < MAX_HEADER_BYTES {
        let mut line = Vec::new();
        let n = reader.read_until(b'\n', &mut line).map_err(|_| ParseError::Empty)?;
        if n == 0 {
            break;
        }
        if line == b"\r\n" || line == b"\n" {
            header_done = true;
            break;
        }
        if raw_head.len() + line.len() > MAX_HEADER_BYTES {
            return Err(ParseError::BadRequest("Header HTTP terlalu besar"));
        }
        raw_head.extend_from_slice(&line);
    }
    if raw_head.is_empty() {
        return Err(ParseError::Empty);
    }
    if !header_done {
        return Err(ParseError::BadRequest("Header HTTP tidak lengkap"));
    }

    let head_str = std::str::from_utf8(&raw_head).map_err(|_| ParseError::BadRequest("Header bukan UTF-8 valid"))?;
    let mut lines = head_str.lines();
    let req_line = lines.next().ok_or(ParseError::Empty)?.trim_end_matches('\r');
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or(ParseError::BadRequest("Method HTTP hilang"))?.to_ascii_uppercase();
    let target = parts.next().ok_or(ParseError::BadRequest("Target URL hilang"))?.to_string();
    let version = parts.next().ok_or(ParseError::BadRequest("Versi HTTP hilang"))?;
    if !version.starts_with("HTTP/1.") {
        return Err(ParseError::BadRequest("Versi HTTP tidak didukung"));
    }

    let mut content_len: usize = 0;
    let mut host: Option<String> = None;
    let mut origin: Option<String> = None;
    for hline in lines {
        let hline = hline.trim_end_matches('\r');
        if let Some((name, val)) = hline.split_once(':') {
            let name = name.trim();
            let val = val.trim();
            if name.eq_ignore_ascii_case("content-length") {
                content_len = val.parse::<usize>().map_err(|_| ParseError::BadRequest("Content-Length tidak valid"))?;
                if content_len > MAX_BODY_BYTES {
                    return Err(ParseError::PayloadTooLarge);
                }
            } else if name.eq_ignore_ascii_case("host") {
                host = Some(val.to_string());
            } else if name.eq_ignore_ascii_case("origin") {
                origin = Some(val.to_string());
            }
        }
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).map_err(|_| ParseError::BadRequest("Body HTTP terputus"))?;
    }
    Ok(HttpRequest { method, target, host, origin, body })
}

fn send_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8], head_only: bool) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    if !head_only && !body.is_empty() {
        let _ = stream.write_all(body);
    }
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

fn has_unsafe_path_tokens(raw_path: &str) -> bool {
    let lower = raw_path.to_ascii_lowercase();
    raw_path.contains("..")
        || raw_path.contains('\\')
        || raw_path.contains('\0')
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%00")
}

fn is_allowed_loopback_headers(req: &HttpRequest, port: u16) -> bool {
    let h_ok = match req.host.as_deref() {
        Some(h) => h.eq_ignore_ascii_case(&format!("127.0.0.1:{port}")) || h.eq_ignore_ascii_case(&format!("localhost:{port}")),
        None => true,
    };
    let o_ok = match req.origin.as_deref() {
        Some(o) => {
            o.eq_ignore_ascii_case(&format!("http://127.0.0.1:{port}")) || o.eq_ignore_ascii_case(&format!("http://localhost:{port}"))
        }
        None => true,
    };
    h_ok && o_ok
}

fn handle_client(mut stream: TcpStream, ui_canon: &Path, events: &Arc<Mutex<Vec<serde_json::Value>>>, port: u16) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let req = match read_http_request(&mut stream) {
        Ok(r) => r,
        Err(ParseError::Empty) => {
            let _ = stream.shutdown(Shutdown::Both);
            return;
        }
        Err(ParseError::BadRequest(msg)) => {
            send_response(&mut stream, "400 Bad Request", "text/plain; charset=utf-8", msg.as_bytes(), false);
            return;
        }
        Err(ParseError::PayloadTooLarge) => {
            send_response(&mut stream, "413 Payload Too Large", "text/plain; charset=utf-8", b"Payload terlalu besar", false);
            return;
        }
    };
    if !is_allowed_loopback_headers(&req, port) {
        send_response(&mut stream, "403 Forbidden", "text/plain; charset=utf-8", b"Host/Origin tidak diizinkan", false);
        return;
    }

    let raw_url = req.target.split('?').next().unwrap_or("/");
    if has_unsafe_path_tokens(raw_url) {
        send_response(&mut stream, "400 Bad Request", "text/plain; charset=utf-8", b"Path tidak valid", false);
        return;
    }

    if let Some(cmd) = raw_url.strip_prefix("/invoke/") {
        if req.method != "POST" {
            send_response(&mut stream, "405 Method Not Allowed", "text/plain; charset=utf-8", b"Gunakan POST", false);
            return;
        }
        let args: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or(serde_json::Value::Null);
        let ev = events.clone();
        let emit = move |p: tautdb_lib::transfer::Progress| {
            if let Ok(mut guard) = ev.lock() {
                guard.push(serde_json::to_value(p).unwrap_or(serde_json::Value::Null));
            }
        };
        let out = match tautdb_lib::dispatch(cmd, &args, &emit) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }),
            Err(e) => serde_json::json!({ "ok": false, "error": e }),
        };
        send_response(&mut stream, "200 OK", "application/json", out.to_string().as_bytes(), false);
        return;
    }

    if !matches!(req.method.as_str(), "GET" | "HEAD") {
        send_response(&mut stream, "405 Method Not Allowed", "text/plain; charset=utf-8", b"Gunakan GET atau HEAD", false);
        return;
    }
    let head_only = req.method == "HEAD";

    if raw_url == "/events" {
        let list: Vec<_> = events.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
        let payload = serde_json::to_vec(&list).unwrap_or_else(|_| b"[]".to_vec());
        send_response(&mut stream, "200 OK", "application/json", &payload, head_only);
        return;
    }

    let rel = if raw_url == "/" { "index.html" } else { raw_url.trim_start_matches('/') };
    let candidate = ui_canon.join(rel);
    let Ok(resolved) = candidate.canonicalize() else {
        send_response(&mut stream, "404 Not Found", "text/plain; charset=utf-8", b"Tidak ditemukan", head_only);
        return;
    };
    if !resolved.starts_with(ui_canon) || !resolved.is_file() {
        send_response(&mut stream, "404 Not Found", "text/plain; charset=utf-8", b"Tidak ditemukan", head_only);
        return;
    }

    match std::fs::read(&resolved) {
        Ok(mut bytes) => {
            let ct = match rel.rsplit('.').next() {
                Some("html") => "text/html; charset=utf-8",
                Some("css") => "text/css; charset=utf-8",
                Some("js") => "application/javascript; charset=utf-8",
                Some("svg") => "image/svg+xml",
                Some("png") => "image/png",
                Some("ico") => "image/x-icon",
                Some("json") => "application/json",
                _ => "application/octet-stream",
            };
            if rel == "index.html" {
                let s = String::from_utf8_lossy(&bytes).replacen("<head>", &format!("<head>{SHIM}"), 1);
                bytes = s.into_bytes();
            }
            send_response(&mut stream, "200 OK", ct, &bytes, head_only);
        }
        Err(_) => send_response(&mut stream, "404 Not Found", "text/plain; charset=utf-8", b"Tidak ditemukan", head_only),
    }
}

fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(1430);
    let data = std::env::temp_dir().join("ads_ui_bridge");
    let _ = std::fs::remove_dir_all(&data);
    std::env::set_var("ADS_MEMORY_SECRETS", "1");
    std::env::set_var("ADS_DATA_DIR", &data);
    // Jangan munculkan dialog Touch ID sungguhan saat pengujian otomatis.
    std::env::set_var("ADS_NO_SYSTEM_AUTH", "1");

    let ui_canon = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui").canonicalize().expect("ui dir");
    let events: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("port");
    eprintln!("UI bridge siap di http://127.0.0.1:{port}");

    for incoming in listener.incoming() {
        let Ok(stream) = incoming else { continue };
        let events = events.clone();
        let ui_canon = ui_canon.clone();
        std::thread::spawn(move || handle_client(stream, &ui_canon, &events, port));
    }
}
