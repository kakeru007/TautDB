//! Generator konfigurasi server tujuan versi LTS (side-by-side) dan pengelola staging Docker lokal.
//!
//! Seluruh container yang dijalankan dibatasi ketat pada awalan nama `ads-lts-` dan hanya terikat
//! ke `127.0.0.1` agar aman, terisolasi, dan tidak menyentuh server sumber produksi.

use serde::{Deserialize, Serialize};
use std::net::TcpListener;
use std::process::Command;
use std::time::{Duration, Instant};

use rand::distr::{Alphanumeric, SampleString};

use crate::driver::{self, Engine};
use crate::lifecycle;
use crate::store::{self, ConnConfig};

const CONTAINER_PREFIX: &str = "ads-lts-";
const DEFAULT_DB_NAME: &str = "migrasi_lts";
const TEMPLATE_PASS: &str = "UbahPasswordKuat_2026!";

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct ProvisionReq {
    pub engine: String,
    pub version: Option<String>,
    pub port: Option<u16>,
    pub container_name: Option<String>,
    pub db_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OsInstallGuide {
    pub os: String,
    pub package_manager: String,
    pub commands: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProvisionPlan {
    pub engine: String,
    pub engine_label: String,
    pub version: String,
    pub eol: String,
    pub image: String,
    pub container_name: String,
    pub host: String,
    pub port: u16,
    pub container_port: u16,
    pub db_user: String,
    pub db_name: String,
    pub compose_yaml: String,
    pub docker_run: String,
    pub os_guides: Vec<OsInstallGuide>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ManagedContainer {
    pub name: String,
    pub image: String,
    pub status: String,
    pub ports: String,
    pub running: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DockerStatus {
    pub available: bool,
    pub server_version: Option<String>,
    pub error: Option<String>,
    pub containers: Vec<ManagedContainer>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct DockerStartReq {
    pub engine: String,
    pub version: Option<String>,
    pub port: Option<u16>,
    pub container_name: Option<String>,
    pub db_name: Option<String>,
    pub connection_name: Option<String>,
    pub save_connection: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DockerStartResult {
    pub container_name: String,
    pub image: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub db_name: String,
    pub saved_connection: Option<ConnConfig>,
    pub server_info: serde_json::Value,
}

fn parse_supported_engine(raw: &str) -> Result<Engine, String> {
    let eng = Engine::from_str_loose(raw);
    match eng {
        Engine::MariaDb | Engine::MySql | Engine::Postgres => Ok(eng),
        Engine::Sqlite => Err("SQLite adalah database berkas lokal dan tidak memerlukan server/container LTS terpisah.".into()),
    }
}

fn engine_slug(eng: Engine) -> &'static str {
    match eng {
        Engine::MariaDb => "mariadb",
        Engine::MySql => "mysql",
        Engine::Postgres => "postgres",
        Engine::Sqlite => "sqlite",
    }
}

fn engine_label(eng: Engine) -> &'static str {
    match eng {
        Engine::MariaDb => "MariaDB",
        Engine::MySql => "MySQL",
        Engine::Postgres => "PostgreSQL",
        Engine::Sqlite => "SQLite",
    }
}

pub fn validate_version(raw: &str) -> Result<String, String> {
    let v = raw.trim();
    if v.is_empty() || v.len() > 16 {
        return Err("Versi target harus diisi (maks 16 karakter, contoh: 11.4, 8.4, 17).".into());
    }
    if !v.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return Err("Versi target hanya boleh berisi angka dan titik (contoh: 11.4).".into());
    }
    if !v.starts_with(|c: char| c.is_ascii_digit()) || !v.ends_with(|c: char| c.is_ascii_digit()) || v.contains("..") {
        return Err("Format versi target tidak valid (contoh yang benar: 11.4 atau 17).".into());
    }
    Ok(v.to_string())
}

pub fn validate_port(port: u16) -> Result<u16, String> {
    if port < 1024 {
        return Err("Port harus berada di rentang 1024–65535 agar tidak bentrok dengan port sistem.".into());
    }
    Ok(port)
}

pub fn validate_container_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.len() <= CONTAINER_PREFIX.len() || name.len() > 48 {
        return Err("Nama container harus diawali `ads-lts-` dengan panjang total 9–48 karakter.".into());
    }
    if !name.starts_with(CONTAINER_PREFIX) {
        return Err("Demi keamanan, aplikasi hanya mengelola container dengan awalan `ads-lts-`.".into());
    }
    if !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') {
        return Err("Nama container hanya boleh berisi huruf kecil a-z, angka 0-9, `-`, dan `_`.".into());
    }
    Ok(name.to_string())
}

pub fn validate_db_name(raw: &str) -> Result<String, String> {
    let db = raw.trim();
    if db.is_empty() || db.len() > 64 {
        return Err("Nama database awal harus diisi (maks 64 karakter).".into());
    }
    if !db.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        return Err("Nama database awal harus diawali huruf atau `_`.".into());
    }
    if !db.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("Nama database hanya boleh berisi huruf, angka, dan `_`.".into());
    }
    Ok(db.to_string())
}

fn default_side_by_side_port(eng: Engine) -> u16 {
    match eng {
        Engine::MariaDb => 3307,
        Engine::MySql => 3308,
        Engine::Postgres => 5433,
        Engine::Sqlite => 0,
    }
}

fn default_container_name(eng: Engine, version: &str) -> String {
    let ver_slug = version.replace('.', "-");
    let raw = format!("{CONTAINER_PREFIX}{}-{ver_slug}", engine_slug(eng));
    raw.chars().take(48).collect()
}

struct ResolvedSpec {
    eng: Engine,
    slug: &'static str,
    label: &'static str,
    version: String,
    eol: String,
    image: String,
    container_name: String,
    port: u16,
    container_port: u16,
    db_user: &'static str,
    db_name: String,
}

fn resolve_spec(
    engine: &str,
    version_opt: Option<&str>,
    port_opt: Option<u16>,
    container_opt: Option<&str>,
    db_opt: Option<&str>,
) -> Result<ResolvedSpec, String> {
    let eng = parse_supported_engine(engine)?;
    let (rec_ver, rec_eol) = lifecycle::recommended_for(eng).unwrap_or_default();
    let version = match version_opt.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => validate_version(v)?,
        None => rec_ver.clone(),
    };
    let eol = if version == rec_ver { rec_eol } else { String::new() };
    let port = validate_port(port_opt.unwrap_or_else(|| default_side_by_side_port(eng)))?;
    let container_name = match container_opt.map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => validate_container_name(c)?,
        None => validate_container_name(&default_container_name(eng, &version))?,
    };
    let db_name = match db_opt.map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => validate_db_name(d)?,
        None => DEFAULT_DB_NAME.to_string(),
    };
    let (image, container_port, db_user) = match eng {
        Engine::MariaDb => (format!("mariadb:{version}"), 3306, "root"),
        Engine::MySql => (format!("mysql:{version}"), 3306, "root"),
        Engine::Postgres => (format!("postgres:{version}"), 5432, "postgres"),
        Engine::Sqlite => unreachable!(),
    };
    Ok(ResolvedSpec {
        eng,
        slug: engine_slug(eng),
        label: engine_label(eng),
        version,
        eol,
        image,
        container_name,
        port,
        container_port,
        db_user,
        db_name,
    })
}

fn build_compose_yaml(s: &ResolvedSpec) -> String {
    let vol = format!("{}_data", s.container_name.replace('-', "_"));
    match s.eng {
        Engine::MariaDb => format!(
            "services:\n  {name}:\n    image: {img}\n    container_name: {name}\n    restart: unless-stopped\n    ports:\n      - \"127.0.0.1:{port}:3306\"\n    environment:\n      MARIADB_ROOT_PASSWORD: \"{pw}\"\n      MARIADB_DATABASE: \"{db}\"\n    volumes:\n      - {vol}:/var/lib/mysql\n    healthcheck:\n      test: [\"CMD\", \"healthcheck.sh\", \"--connect\", \"--innodb_initialized\"]\n      interval: 10s\n      timeout: 5s\n      retries: 6\n\nvolumes:\n  {vol}:\n",
            name = s.container_name,
            img = s.image,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            vol = vol,
        ),
        Engine::MySql => format!(
            "services:\n  {name}:\n    image: {img}\n    container_name: {name}\n    restart: unless-stopped\n    ports:\n      - \"127.0.0.1:{port}:3306\"\n    environment:\n      MYSQL_ROOT_PASSWORD: \"{pw}\"\n      MYSQL_DATABASE: \"{db}\"\n    volumes:\n      - {vol}:/var/lib/mysql\n    healthcheck:\n      test: [\"CMD\", \"mysqladmin\", \"ping\", \"-h\", \"localhost\", \"-u\", \"root\", \"-p{pw}\"]\n      interval: 10s\n      timeout: 5s\n      retries: 6\n\nvolumes:\n  {vol}:\n",
            name = s.container_name,
            img = s.image,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            vol = vol,
        ),
        Engine::Postgres => format!(
            "services:\n  {name}:\n    image: {img}\n    container_name: {name}\n    restart: unless-stopped\n    ports:\n      - \"127.0.0.1:{port}:5432\"\n    environment:\n      POSTGRES_PASSWORD: \"{pw}\"\n      POSTGRES_DB: \"{db}\"\n    volumes:\n      - {vol}:/var/lib/postgresql/data\n    healthcheck:\n      test: [\"CMD-SHELL\", \"pg_isready -U postgres -d {db}\"]\n      interval: 10s\n      timeout: 5s\n      retries: 6\n\nvolumes:\n  {vol}:\n",
            name = s.container_name,
            img = s.image,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            vol = vol,
        ),
        Engine::Sqlite => String::new(),
    }
}

fn build_docker_run(s: &ResolvedSpec) -> String {
    let vol = format!("{}_data", s.container_name.replace('-', "_"));
    match s.eng {
        Engine::MariaDb => format!(
            "docker run -d \\\n  --name {name} \\\n  -p 127.0.0.1:{port}:3306 \\\n  -e MARIADB_ROOT_PASSWORD='{pw}' \\\n  -e MARIADB_DATABASE='{db}' \\\n  -v {vol}:/var/lib/mysql \\\n  {img}",
            name = s.container_name,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            vol = vol,
            img = s.image,
        ),
        Engine::MySql => format!(
            "docker run -d \\\n  --name {name} \\\n  -p 127.0.0.1:{port}:3306 \\\n  -e MYSQL_ROOT_PASSWORD='{pw}' \\\n  -e MYSQL_DATABASE='{db}' \\\n  -v {vol}:/var/lib/mysql \\\n  {img}",
            name = s.container_name,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            vol = vol,
            img = s.image,
        ),
        Engine::Postgres => format!(
            "docker run -d \\\n  --name {name} \\\n  -p 127.0.0.1:{port}:5432 \\\n  -e POSTGRES_PASSWORD='{pw}' \\\n  -e POSTGRES_DB='{db}' \\\n  -v {vol}:/var/lib/postgresql/data \\\n  {img}",
            name = s.container_name,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            vol = vol,
            img = s.image,
        ),
        Engine::Sqlite => String::new(),
    }
}

fn build_os_guides(s: &ResolvedSpec) -> Vec<OsInstallGuide> {
    match s.eng {
        Engine::MariaDb => vec![
            OsInstallGuide {
                os: "Ubuntu / Debian".into(),
                package_manager: "apt (Repo Resmi MariaDB)".into(),
                commands: format!(
                    "# Pasang di server baru / terpisah (jangan menimpa server lama yang masih aktif)\nsudo apt-get update && sudo apt-get install -y curl apt-transport-https\ncurl -LsS https://r.mariadb.com/downloads/mariadb_repo_setup | sudo bash -s -- --mariadb-server-version=\"mariadb-{ver}\"\nsudo apt-get update && sudo apt-get install -y mariadb-server\nsudo systemctl enable --now mariadb\nsudo mariadb-secure-installation",
                    ver = s.version
                ),
            },
            OsInstallGuide {
                os: "RHEL / Rocky / AlmaLinux".into(),
                package_manager: "dnf (Repo Resmi MariaDB)".into(),
                commands: format!(
                    "curl -LsS https://r.mariadb.com/downloads/mariadb_repo_setup | sudo bash -s -- --mariadb-server-version=\"mariadb-{ver}\"\nsudo dnf install -y MariaDB-server MariaDB-client\nsudo systemctl enable --now mariadb\nsudo mariadb-secure-installation",
                    ver = s.version
                ),
            },
            OsInstallGuide {
                os: "macOS (Homebrew)".into(),
                package_manager: "brew".into(),
                commands: format!(
                    "brew install mariadb@{ver}\nbrew services start mariadb@{ver}",
                    ver = s.version
                ),
            },
        ],
        Engine::MySql => vec![
            OsInstallGuide {
                os: "Ubuntu / Debian".into(),
                package_manager: "apt (Oracle MySQL APT)".into(),
                commands: format!(
                    "# Unduh konfigurator repo resmi Oracle dari https://dev.mysql.com/downloads/repo/apt/\n# Saat dpkg meminta pilihan seri, pilih mysql-{ver}-lts\nsudo apt-get update && sudo apt-get install -y mysql-server\nsudo systemctl enable --now mysql\nsudo mysql_secure_installation",
                    ver = s.version
                ),
            },
            OsInstallGuide {
                os: "RHEL / Rocky / AlmaLinux".into(),
                package_manager: "dnf (MySQL Community Yum)".into(),
                commands: format!(
                    "# Aktifkan repo MySQL {ver} LTS dari https://dev.mysql.com/downloads/repo/yum/\nsudo dnf install -y mysql-community-server\nsudo systemctl enable --now mysqld",
                    ver = s.version
                ),
            },
            OsInstallGuide {
                os: "macOS (Homebrew)".into(),
                package_manager: "brew".into(),
                commands: format!(
                    "brew install mysql@{ver}\nbrew services start mysql@{ver}",
                    ver = s.version
                ),
            },
        ],
        Engine::Postgres => vec![
            OsInstallGuide {
                os: "Ubuntu / Debian".into(),
                package_manager: "apt (PGDG Resmi PostgreSQL)".into(),
                commands: format!(
                    "sudo apt-get update && sudo apt-get install -y postgresql-common\nsudo /usr/share/postgresql-common/pgdg/apt.postgresql.org.sh\nsudo apt-get install -y postgresql-{ver}\nsudo systemctl enable --now postgresql",
                    ver = s.version
                ),
            },
            OsInstallGuide {
                os: "RHEL / Rocky / AlmaLinux".into(),
                package_manager: "dnf (PGDG Resmi PostgreSQL)".into(),
                commands: format!(
                    "sudo dnf install -y https://download.postgresql.org/pub/repos/yum/reporpms/EL-9-x86_64/pgdg-redhat-repo-latest.noarch.rpm\nsudo dnf -qy module disable postgresql\nsudo dnf install -y postgresql{ver}-server\nsudo /usr/pgsql-{ver}/bin/postgresql-{ver}-setup initdb\nsudo systemctl enable --now postgresql-{ver}",
                    ver = s.version
                ),
            },
            OsInstallGuide {
                os: "macOS (Homebrew)".into(),
                package_manager: "brew".into(),
                commands: format!(
                    "brew install postgresql@{ver}\nbrew services start postgresql@{ver}",
                    ver = s.version
                ),
            },
        ],
        Engine::Sqlite => Vec::new(),
    }
}

/// Hasilkan konfigurasi & panduan penyediaan server tujuan versi LTS secara side-by-side.
pub fn plan(req: &ProvisionReq) -> Result<ProvisionPlan, String> {
    let s = resolve_spec(&req.engine, req.version.as_deref(), req.port, req.container_name.as_deref(), req.db_name.as_deref())?;
    let notes = vec![
        format!("Dipetakan ke 127.0.0.1:{} (port terpisah) agar berjalan side-by-side tanpa mengganggu server lama.", s.port),
        "Untuk pemakaian produksi atau Compose, ganti password placeholder sebelum container dijalankan.".into(),
        "Setelah server tujuan aktif, pindahkan data via Clone Database atau Transfer Lintas Engine — server lama hanya dibaca.".into(),
    ];
    Ok(ProvisionPlan {
        engine: s.slug.into(),
        engine_label: s.label.into(),
        version: s.version.clone(),
        eol: s.eol.clone(),
        image: s.image.clone(),
        container_name: s.container_name.clone(),
        host: "127.0.0.1".into(),
        port: s.port,
        container_port: s.container_port,
        db_user: s.db_user.into(),
        db_name: s.db_name.clone(),
        compose_yaml: build_compose_yaml(&s),
        docker_run: build_docker_run(&s),
        os_guides: build_os_guides(&s),
        notes,
    })
}

fn docker_bin() -> &'static str {
    for p in ["/usr/local/bin/docker", "/opt/homebrew/bin/docker", "/Applications/Docker.app/Contents/Resources/bin/docker"] {
        if std::path::Path::new(p).is_file() {
            return p;
        }
    }
    "docker"
}

/// Periksa ketersediaan Docker CLI/daemon lokal beserta container berawalan `ads-lts-`.
pub fn docker_status() -> DockerStatus {
    let ver = Command::new(docker_bin()).args(["version", "--format", "{{.Server.Version}}"]).output();
    let out = match ver {
        Ok(o) => o,
        Err(e) => {
            return DockerStatus {
                available: false,
                server_version: None,
                error: Some(format!("Docker CLI tidak ditemukan ({e}). Pasang Docker Desktop atau gunakan tab Repo Resmi OS.")),
                containers: Vec::new(),
            };
        }
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return DockerStatus {
            available: false,
            server_version: None,
            error: Some(if stderr.is_empty() {
                "Daemon Docker belum aktif. Buka Docker Desktop terlebih dahulu.".into()
            } else {
                format!("Daemon Docker belum siap: {stderr}")
            }),
            containers: Vec::new(),
        };
    }
    let server_version = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let ps = Command::new(docker_bin())
        .args(["ps", "-a", "--filter", "name=^/ads-lts-", "--format", "{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Ports}}"])
        .output();
    let mut containers = Vec::new();
    if let Ok(po) = ps {
        if po.status.success() {
            let text = String::from_utf8_lossy(&po.stdout);
            for line in text.lines() {
                let mut cols = line.splitn(4, '\t');
                let name = cols.next().unwrap_or("").trim().to_string();
                if !name.starts_with(CONTAINER_PREFIX) {
                    continue;
                }
                let image = cols.next().unwrap_or("").trim().to_string();
                let status = cols.next().unwrap_or("").trim().to_string();
                let ports = cols.next().unwrap_or("").trim().to_string();
                let running = status.starts_with("Up");
                containers.push(ManagedContainer { name, image, status, ports, running });
            }
        }
    }
    DockerStatus { available: true, server_version: (!server_version.is_empty()).then_some(server_version), error: None, containers }
}

fn ensure_port_free(port: u16) -> Result<(), String> {
    TcpListener::bind(("127.0.0.1", port))
        .map(|_| ())
        .map_err(|_| format!("Port 127.0.0.1:{port} sudah terpakai proses atau container lain. Pilih port lain."))
}

fn generate_password() -> String {
    let mut rng = rand::rng();
    Alphanumeric.sample_string(&mut rng, 20)
}

fn docker_cleanup_with_logs(container_name: &str) -> String {
    let logs = Command::new(docker_bin())
        .args(["logs", "--tail", "30", container_name])
        .output()
        .ok()
        .map(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let stderr = String::from_utf8_lossy(&o.stderr);
            format!("{stdout}{stderr}").trim().to_string()
        })
        .unwrap_or_default();
    let _ = Command::new(docker_bin()).args(["rm", "-f", container_name]).output();
    logs
}

fn container_is_running(container_name: &str) -> bool {
    Command::new(docker_bin())
        .args(["inspect", "-f", "{{.State.Running}}", container_name])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false)
}

fn staging_engine_args(eng: Engine) -> &'static [&'static str] {
    match eng {
        Engine::MariaDb | Engine::MySql => {
            &["--max-allowed-packet=134217728", "--performance-schema=OFF", "--skip-log-bin", "--innodb-flush-log-at-trx-commit=2"]
        }
        Engine::Postgres | Engine::Sqlite => &[],
    }
}

/// Jalankan container staging LTS lokal via Docker Desktop, tunggu hingga siap dikoneksi,
/// dan opsional simpan profil koneksinya (peran `target`, lingkungan `staging`).
pub fn docker_start(req: &DockerStartReq, emit: &dyn Fn(crate::transfer::Progress)) -> Result<DockerStartResult, String> {
    let report = |done: u64, total: u64, msg: String| {
        emit(crate::transfer::Progress { job: String::new(), stage: "provision".into(), done, total, message: msg });
    };
    let s = resolve_spec(&req.engine, req.version.as_deref(), req.port, req.container_name.as_deref(), req.db_name.as_deref())?;
    let st = docker_status();
    if !st.available {
        return Err(st.error.unwrap_or_else(|| "Docker belum tersedia.".into()));
    }
    if st.containers.iter().any(|c| c.name == s.container_name) {
        return Err(format!("Container `{}` sudah ada. Hentikan/hapus dulu atau gunakan nama lain.", s.container_name));
    }
    ensure_port_free(s.port)?;

    let has_img = Command::new(docker_bin()).args(["image", "inspect", &s.image]).output().map(|o| o.status.success()).unwrap_or(false);
    if !has_img {
        report(0, 0, format!("Mengunduh image Docker {} (pertama kali ±400–600 MB, mohon tunggu)…", s.image));
        let pull =
            Command::new(docker_bin()).args(["pull", &s.image]).output().map_err(|e| format!("Gagal mengunduh image {}: {e}", s.image))?;
        if !pull.status.success() {
            let stderr = String::from_utf8_lossy(&pull.stderr).trim().to_string();
            return Err(format!("Gagal mengunduh image `{}`: {stderr}", s.image));
        }
    }

    report(0, 90, format!("Menjalankan container `{}` di 127.0.0.1:{}…", s.container_name, s.port));
    let password = generate_password();
    let port_map = format!("127.0.0.1:{}:{}", s.port, s.container_port);
    let mut args = vec!["run".to_string(), "-d".to_string(), "--name".to_string(), s.container_name.clone(), "-p".to_string(), port_map];
    match s.eng {
        Engine::MariaDb => {
            args.extend(["-e".into(), format!("MARIADB_ROOT_PASSWORD={password}"), "-e".into(), format!("MARIADB_DATABASE={}", s.db_name)]);
        }
        Engine::MySql => {
            args.extend(["-e".into(), format!("MYSQL_ROOT_PASSWORD={password}"), "-e".into(), format!("MYSQL_DATABASE={}", s.db_name)]);
        }
        Engine::Postgres => {
            args.extend(["-e".into(), format!("POSTGRES_PASSWORD={password}"), "-e".into(), format!("POSTGRES_DB={}", s.db_name)]);
        }
        Engine::Sqlite => unreachable!(),
    }
    args.push(s.image.clone());
    args.extend(staging_engine_args(s.eng).iter().map(|flag| (*flag).to_string()));

    let run = Command::new(docker_bin()).args(&args).output().map_err(|e| format!("Gagal menjalankan docker run: {e}"))?;
    if !run.status.success() {
        let stderr = String::from_utf8_lossy(&run.stderr).trim().to_string();
        return Err(format!("Gagal memulai container `{}`: {stderr}", s.container_name));
    }

    let conn = ConnConfig {
        id: String::new(),
        name: req
            .connection_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| n.to_string())
            .unwrap_or_else(|| format!("Target LTS {} {} (Docker)", s.label, s.version)),
        engine: s.slug.into(),
        host: "127.0.0.1".into(),
        port: s.port,
        user: s.db_user.into(),
        pass: password.clone(),
        default_db: s.db_name.clone(),
        tls: false,
        tls_mode: "off".into(),
        tls_ca: String::new(),
        role: "target".into(),
        env: "staging".into(),
        ..Default::default()
    };

    let started = Instant::now();
    let deadline = started + Duration::from_secs(90);
    let mut last_err;
    let server_info = loop {
        match driver::test_connection(&conn) {
            Ok(info) => break info,
            Err(e) => last_err = e,
        }
        if !container_is_running(&s.container_name) {
            let logs = docker_cleanup_with_logs(&s.container_name);
            return Err(format!(
                "Container `{}` berhenti sebelum siap menerima koneksi. {last_err}{}",
                s.container_name,
                if logs.is_empty() { String::new() } else { format!("\nLog terakhir:\n{logs}") }
            ));
        }
        let elapsed = started.elapsed().as_secs().min(90);
        if Instant::now() >= deadline {
            let logs = docker_cleanup_with_logs(&s.container_name);
            return Err(format!(
                "Batas waktu 90 detik menunggu container `{}` siap ({last_err}).{}",
                s.container_name,
                if logs.is_empty() { String::new() } else { format!("\nLog terakhir:\n{logs}") }
            ));
        }
        report(elapsed, 90, format!("Menunggu {} {} siap menerima koneksi ({elapsed}/90 dtk)…", s.label, s.version));
        std::thread::sleep(Duration::from_millis(1500));
    };

    report(90, 90, "Container siap & menyimpan profil koneksi…".into());
    let save_conn = req.save_connection.unwrap_or(true);
    let saved_connection = if save_conn { Some(store::save(conn)?) } else { None };

    Ok(DockerStartResult {
        container_name: s.container_name,
        image: s.image,
        host: "127.0.0.1".into(),
        port: s.port,
        user: s.db_user.into(),
        password,
        db_name: s.db_name,
        saved_connection,
        server_info,
    })
}

/// Hentikan dan hapus container staging LTS milik aplikasi (`ads-lts-*`).
pub fn docker_stop(container_name: &str) -> Result<String, String> {
    let clean = validate_container_name(container_name)?;
    let out = Command::new(docker_bin()).args(["rm", "-f", &clean]).output().map_err(|e| format!("Gagal menjalankan docker rm: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("Gagal menghentikan container `{clean}`: {stderr}"));
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_plans_for_supported_engines() {
        let maria = plan(&ProvisionReq { engine: "mariadb".into(), ..Default::default() }).unwrap();
        assert_eq!(maria.engine, "mariadb");
        assert_eq!(maria.port, 3307);
        assert!(maria.compose_yaml.contains("127.0.0.1:3307:3306"));
        assert!(maria.compose_yaml.contains("image: mariadb:11.4"));
        assert!(maria.docker_run.contains("MARIADB_ROOT_PASSWORD"));
        assert_eq!(maria.os_guides.len(), 3);

        let mysql = plan(&ProvisionReq { engine: "mysql".into(), ..Default::default() }).unwrap();
        assert_eq!(mysql.image, "mysql:8.4");
        assert_eq!(mysql.port, 3308);
        assert!(mysql.compose_yaml.contains("MYSQL_ROOT_PASSWORD"));

        let pg = plan(&ProvisionReq { engine: "postgres".into(), ..Default::default() }).unwrap();
        assert_eq!(pg.image, "postgres:17");
        assert_eq!(pg.port, 5433);
        assert_eq!(pg.db_user, "postgres");
        assert!(pg.compose_yaml.contains("127.0.0.1:5433:5432"));
        assert!(pg.compose_yaml.contains("POSTGRES_PASSWORD"));
    }

    #[test]
    fn rejects_invalid_inputs_and_sqlite() {
        assert!(plan(&ProvisionReq { engine: "sqlite".into(), ..Default::default() }).is_err());
        assert!(validate_version("11.4; rm -rf /").is_err());
        assert!(validate_version("11..4").is_err());
        assert!(validate_version("11.4").is_ok());

        assert!(validate_port(80).is_err());
        assert!(validate_port(3307).is_ok());

        assert!(validate_container_name("mariadb-prod").is_err());
        assert!(validate_container_name("ads-lts-bad name").is_err());
        assert!(validate_container_name("ads-lts-mariadb-11-4").is_ok());
        assert!(docker_stop("production-db").is_err());

        assert!(validate_db_name("123bad").is_err());
        assert!(validate_db_name("db;drop").is_err());
        assert!(validate_db_name("migrasi_lts").is_ok());

        let mysql_flags = staging_engine_args(Engine::MySql);
        assert!(mysql_flags.contains(&"--max-allowed-packet=134217728"));
        assert!(mysql_flags.contains(&"--performance-schema=OFF"));
        assert!(mysql_flags.contains(&"--skip-log-bin"));
        assert!(mysql_flags.contains(&"--innodb-flush-log-at-trx-commit=2"));
        assert_eq!(staging_engine_args(Engine::MariaDb), mysql_flags);
        assert!(staging_engine_args(Engine::Postgres).is_empty());
    }
}
