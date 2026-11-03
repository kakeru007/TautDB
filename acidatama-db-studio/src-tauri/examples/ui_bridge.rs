//! Bridge HTTP KHUSUS PENGUJIAN UI (tidak ikut ter-bundle ke aplikasi).
//! Menyajikan ../ui lewat http://127.0.0.1:PORT dan meneruskan invoke() ke backend asli.
//! Password hanya di memori (ADS_MEMORY_SECRETS=1), data di folder temp.
//!   cargo run --example ui_bridge -- 1430

use std::sync::{Arc, Mutex};
use tiny_http::{Header, Response, Server};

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

fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(1430);
    let data = std::env::temp_dir().join("ads_ui_bridge");
    let _ = std::fs::remove_dir_all(&data);
    std::env::set_var("ADS_MEMORY_SECRETS", "1");
    std::env::set_var("ADS_DATA_DIR", &data);
    // Jangan munculkan dialog Touch ID sungguhan saat pengujian otomatis.
    std::env::set_var("ADS_NO_SYSTEM_AUTH", "1");
    let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui");
    let events: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let server = Server::http(("127.0.0.1", port)).expect("port");
    eprintln!("UI bridge siap di http://127.0.0.1:{port}");

    for mut req in server.incoming_requests() {
        let url = req.url().split('?').next().unwrap_or("/").to_string();
        let events = events.clone();
        let ui = ui.clone();
        std::thread::spawn(move || {
            if let Some(cmd) = url.strip_prefix("/invoke/") {
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let args: serde_json::Value = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
                let ev = events.clone();
                let emit = move |p: acidatama_db_studio_lib::transfer::Progress| {
                    ev.lock().unwrap().push(serde_json::to_value(p).unwrap());
                };
                let out = match acidatama_db_studio_lib::dispatch(cmd, &args, &emit) {
                    Ok(v) => serde_json::json!({ "ok": true, "value": v }),
                    Err(e) => serde_json::json!({ "ok": false, "error": e }),
                };
                let _ = req.respond(
                    Response::from_string(out.to_string()).with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
                );
                return;
            }
            if url == "/events" {
                let list: Vec<_> = std::mem::take(&mut *events.lock().unwrap());
                let _ = req.respond(Response::from_string(serde_json::to_string(&list).unwrap()));
                return;
            }
            let file = if url == "/" { "index.html".to_string() } else { url.trim_start_matches('/').to_string() };
            if file.contains("..") {
                let _ = req.respond(Response::empty(400));
                return;
            }
            match std::fs::read(ui.join(&file)) {
                Ok(mut bytes) => {
                    let ct = match file.rsplit('.').next() {
                        Some("html") => "text/html; charset=utf-8",
                        Some("css") => "text/css",
                        Some("js") => "application/javascript",
                        _ => "application/octet-stream",
                    };
                    if file == "index.html" {
                        let s = String::from_utf8_lossy(&bytes).replacen("<head>", &format!("<head>{SHIM}"), 1);
                        bytes = s.into_bytes();
                    }
                    let _ = req.respond(Response::from_data(bytes).with_header(Header::from_bytes("Content-Type", ct).unwrap()));
                }
                Err(_) => {
                    let _ = req.respond(Response::empty(404));
                }
            }
        });
    }
}
