//! Generator konfigurasi server tujuan versi LTS (side-by-side) dan pengelola staging lokal (Docker / Podman / Native OS).
//!
//! Seluruh container yang dijalankan dibatasi ketat pada awalan nama `ads-lts-` dan hanya terikat
//! ke `127.0.0.1` agar aman, terisolasi, dan tidak menyentuh server sumber produksi.

use serde::{Deserialize, Serialize};
use std::net::TcpListener;
use std::path::{Component, Path};
use std::time::{Duration, Instant};

use rand::distr::{Alphanumeric, SampleString};

use crate::driver::{self, Engine};
use crate::lifecycle;
use crate::store::{self, ConnConfig};

const CONTAINER_PREFIX: &str = "ads-lts-";
const DEFAULT_DB_NAME: &str = "migrasi_lts";
const TEMPLATE_PASS: &str = "UbahPasswordKuat_2026!";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeKind {
    #[default]
    Docker,
    Podman,
    NativeOs,
}

impl RuntimeKind {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        let s = raw.unwrap_or("").trim().to_ascii_lowercase();
        match s.as_str() {
            "" | "docker" => Ok(Self::Docker),
            "podman" => Ok(Self::Podman),
            "native_os" | "native" | "os" => Ok(Self::NativeOs),
            _ => Err(format!("Jenis runtime `{}` tidak dikenali (pilih: docker, podman, atau native_os).", raw.unwrap_or(""))),
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
            Self::NativeOs => "native_os",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Docker => "Docker",
            Self::Podman => "Podman",
            Self::NativeOs => "Native OS",
        }
    }

    pub fn cli_name(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
            Self::NativeOs => "",
        }
    }

    pub fn is_container(self) -> bool {
        matches!(self, Self::Docker | Self::Podman)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StorageMode {
    #[default]
    Volume,
    Bind,
    Ephemeral,
}

impl StorageMode {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        let s = raw.unwrap_or("").trim().to_ascii_lowercase();
        match s.as_str() {
            "" | "volume" => Ok(Self::Volume),
            "bind" | "mount" | "host" => Ok(Self::Bind),
            "ephemeral" | "none" | "tmp" => Ok(Self::Ephemeral),
            _ => Err(format!("Mode penyimpanan `{}` tidak dikenali (pilih: volume, bind, atau ephemeral).", raw.unwrap_or(""))),
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Volume => "volume",
            Self::Bind => "bind",
            Self::Ephemeral => "ephemeral",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct ProvisionReq {
    pub engine: String,
    pub version: Option<String>,
    pub port: Option<u16>,
    pub container_name: Option<String>,
    pub db_name: Option<String>,
    pub runtime: Option<String>,
    pub storage_mode: Option<String>,
    pub volume_name: Option<String>,
    pub bind_path: Option<String>,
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
    pub runtime: String,
    pub runtime_label: String,
    pub storage_mode: String,
    pub storage_source: Option<String>,
    pub data_dir: String,
    pub compose_yaml: String,
    pub docker_run: String,
    pub run_cmd: String,
    pub os_guides: Vec<OsInstallGuide>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ManagedContainer {
    pub name: String,
    pub image: String,
    pub status: String,
    pub ports: String,
    pub mounts: String,
    pub running: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DockerStatus {
    pub available: bool,
    pub runtime: String,
    pub runtime_label: String,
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
    pub runtime: Option<String>,
    pub storage_mode: Option<String>,
    pub volume_name: Option<String>,
    pub bind_path: Option<String>,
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
    pub runtime: String,
    pub storage_mode: String,
    pub storage_summary: String,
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

pub fn container_data_dir(eng: Engine, version: &str) -> &'static str {
    match eng {
        Engine::MariaDb | Engine::MySql => "/var/lib/mysql",
        Engine::Postgres => {
            let major = version.split('.').next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(17);
            if major >= 18 {
                "/var/lib/postgresql"
            } else {
                "/var/lib/postgresql/data"
            }
        }
        Engine::Sqlite => "",
    }
}

pub fn validate_volume_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.len() < 2 || name.len() > 64 {
        return Err("Nama volume harus 2–64 karakter.".into());
    }
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return Err("Nama volume harus diawali huruf atau angka a-z/0-9.".into());
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-') {
        return Err("Nama volume hanya boleh berisi huruf, angka, `_`, `.`, dan `-`.".into());
    }
    Ok(name.to_string())
}

fn is_windows_abs(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

pub fn validate_bind_path(raw: &str, require_absolute: bool) -> Result<String, String> {
    let p = raw.trim();
    if p.is_empty() {
        return Err("Path folder host (Bind Mount) wajib diisi.".into());
    }
    if p.len() > 512 {
        return Err("Path folder host terlalu panjang (maks 512 karakter).".into());
    }
    let win_abs = is_windows_abs(p);
    if p.chars().any(|c| c.is_control() || matches!(c, '\0' | '\'' | '"')) || p.match_indices(':').any(|(i, _)| !(win_abs && i == 1)) {
        return Err("Path folder host tidak boleh mengandung karakter `:`, tanda kutip, atau karakter kontrol.".into());
    }
    if Path::new(p).components().any(|c| matches!(c, Component::ParentDir)) || p.split(['/', '\\']).any(|seg| seg == "..") {
        return Err("Path folder host tidak boleh mengandung segmen `..`.".into());
    }
    let cleaned = if win_abs {
        let mut s = p.to_string();
        while s.len() > 3 && (s.ends_with('/') || s.ends_with('\\')) {
            s.pop();
        }
        s
    } else if p.len() > 1 {
        p.trim_end_matches('/').to_string()
    } else {
        p.to_string()
    };
    if require_absolute {
        if !Path::new(&cleaned).is_absolute() && !win_abs {
            return Err(
                "Path folder host harus berupa path absolut (mis. /Volumes/Data/mariadb114 atau C:\\data\\mariadb114) saat menjalankan container."
                    .into(),
            );
        }
        if win_abs {
            let norm = cleaned.replace('/', "\\").to_ascii_lowercase();
            let drive = &norm[..1];
            let blocked_win_exact = [
                format!("{drive}:\\"),
                format!("{drive}:\\windows"),
                format!("{drive}:\\program files"),
                format!("{drive}:\\program files (x86)"),
                format!("{drive}:\\programdata"),
                format!("{drive}:\\system volume information"),
            ];
            let blocked_win_prefix =
                [format!("{drive}:\\windows\\"), format!("{drive}:\\program files\\"), format!("{drive}:\\program files (x86)\\")];
            if blocked_win_exact.contains(&norm) || blocked_win_prefix.iter().any(|pref| norm.starts_with(pref)) {
                return Err(format!("Path `{cleaned}` adalah direktori sistem yang dilindungi — pilih folder data khusus."));
            }
        } else {
            const BLOCKED_EXACT: &[&str] =
                &["/", "/System", "/usr", "/bin", "/sbin", "/etc", "/var", "/Library", "/Applications", "/private/etc", "/private/var"];
            const BLOCKED_PREFIX: &[&str] = &["/System/", "/etc/", "/usr/", "/bin/", "/sbin/", "/private/etc/"];
            if BLOCKED_EXACT.contains(&cleaned.as_str()) || BLOCKED_PREFIX.iter().any(|pref| cleaned.starts_with(pref)) {
                return Err(format!("Path `{cleaned}` adalah direktori sistem yang dilindungi — pilih folder data khusus."));
            }
        }
    }
    Ok(cleaned)
}

fn default_volume_name(container_name: &str) -> String {
    let raw = format!("{}_data", container_name.replace('-', "_"));
    raw.chars().take(64).collect()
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
    runtime: RuntimeKind,
    storage_mode: StorageMode,
    storage_source: Option<String>,
    data_dir: &'static str,
}

fn resolve_spec(req: &ProvisionReq, for_execution: bool) -> Result<ResolvedSpec, String> {
    let eng = parse_supported_engine(&req.engine)?;
    let runtime = RuntimeKind::parse(req.runtime.as_deref())?;
    let storage_mode = StorageMode::parse(req.storage_mode.as_deref())?;
    let (rec_ver, rec_eol) = lifecycle::recommended_for(eng).unwrap_or_default();
    let version = match req.version.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => validate_version(v)?,
        None => rec_ver.clone(),
    };
    let eol = if version == rec_ver { rec_eol } else { String::new() };
    let port = validate_port(req.port.unwrap_or_else(|| default_side_by_side_port(eng)))?;
    let container_name = match req.container_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => validate_container_name(c)?,
        None => validate_container_name(&default_container_name(eng, &version))?,
    };
    let db_name = match req.db_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => validate_db_name(d)?,
        None => DEFAULT_DB_NAME.to_string(),
    };
    let data_dir = container_data_dir(eng, &version);
    let storage_source = if !runtime.is_container() {
        None
    } else {
        match storage_mode {
            StorageMode::Volume => {
                let vol = match req.volume_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(v) => validate_volume_name(v)?,
                    None => validate_volume_name(&default_volume_name(&container_name))?,
                };
                Some(vol)
            }
            StorageMode::Bind => {
                let raw_bind = req.bind_path.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let path = match raw_bind {
                    Some(p) => validate_bind_path(p, for_execution)?,
                    None if for_execution => {
                        return Err("Pilih atau isi path folder host absolut untuk mode Bind Mount terlebih dahulu.".into());
                    }
                    None => validate_bind_path(&format!("./data/{container_name}"), false)?,
                };
                Some(path)
            }
            StorageMode::Ephemeral => None,
        }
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
        runtime,
        storage_mode,
        storage_source,
        data_dir,
    })
}

fn build_compose_yaml(s: &ResolvedSpec) -> String {
    if !s.runtime.is_container() {
        return String::new();
    }
    let (svc_volumes, top_volumes) = match (s.storage_mode, s.storage_source.as_deref()) {
        (StorageMode::Volume, Some(vol)) => (format!("    volumes:\n      - {vol}:{}\n", s.data_dir), format!("\nvolumes:\n  {vol}:\n")),
        (StorageMode::Bind, Some(path)) => (format!("    volumes:\n      - \"{path}:{}\"\n", s.data_dir), String::new()),
        _ => (String::new(), String::new()),
    };
    match s.eng {
        Engine::MariaDb => format!(
            "services:\n  {name}:\n    image: {img}\n    container_name: {name}\n    restart: unless-stopped\n    ports:\n      - \"127.0.0.1:{port}:3306\"\n    environment:\n      MARIADB_ROOT_PASSWORD: \"{pw}\"\n      MARIADB_DATABASE: \"{db}\"\n{svc_vol}    healthcheck:\n      test: [\"CMD\", \"healthcheck.sh\", \"--connect\", \"--innodb_initialized\"]\n      interval: 10s\n      timeout: 5s\n      retries: 6\n{top_vol}",
            name = s.container_name,
            img = s.image,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            svc_vol = svc_volumes,
            top_vol = top_volumes,
        ),
        Engine::MySql => format!(
            "services:\n  {name}:\n    image: {img}\n    container_name: {name}\n    restart: unless-stopped\n    ports:\n      - \"127.0.0.1:{port}:3306\"\n    environment:\n      MYSQL_ROOT_PASSWORD: \"{pw}\"\n      MYSQL_DATABASE: \"{db}\"\n{svc_vol}    healthcheck:\n      test: [\"CMD\", \"mysqladmin\", \"ping\", \"-h\", \"localhost\", \"-u\", \"root\", \"-p{pw}\"]\n      interval: 10s\n      timeout: 5s\n      retries: 6\n{top_vol}",
            name = s.container_name,
            img = s.image,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            svc_vol = svc_volumes,
            top_vol = top_volumes,
        ),
        Engine::Postgres => format!(
            "services:\n  {name}:\n    image: {img}\n    container_name: {name}\n    restart: unless-stopped\n    ports:\n      - \"127.0.0.1:{port}:5432\"\n    environment:\n      POSTGRES_PASSWORD: \"{pw}\"\n      POSTGRES_DB: \"{db}\"\n{svc_vol}    healthcheck:\n      test: [\"CMD-SHELL\", \"pg_isready -U postgres -d {db}\"]\n      interval: 10s\n      timeout: 5s\n      retries: 6\n{top_vol}",
            name = s.container_name,
            img = s.image,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            svc_vol = svc_volumes,
            top_vol = top_volumes,
        ),
        Engine::Sqlite => String::new(),
    }
}

fn build_run_cmd(s: &ResolvedSpec) -> String {
    if !s.runtime.is_container() {
        return String::new();
    }
    let cli = s.runtime.cli_name();
    let vol_line = match (s.storage_mode, s.storage_source.as_deref()) {
        (StorageMode::Volume, Some(vol)) => format!("  -v {vol}:{} \\\n", s.data_dir),
        (StorageMode::Bind, Some(path)) => format!("  -v '{path}:{}' \\\n", s.data_dir),
        _ => String::new(),
    };
    match s.eng {
        Engine::MariaDb => format!(
            "{cli} run -d \\\n  --name {name} \\\n  -p 127.0.0.1:{port}:3306 \\\n  -e MARIADB_ROOT_PASSWORD='{pw}' \\\n  -e MARIADB_DATABASE='{db}' \\\n{vol_line}  {img}",
            name = s.container_name,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            img = s.image,
        ),
        Engine::MySql => format!(
            "{cli} run -d \\\n  --name {name} \\\n  -p 127.0.0.1:{port}:3306 \\\n  -e MYSQL_ROOT_PASSWORD='{pw}' \\\n  -e MYSQL_DATABASE='{db}' \\\n{vol_line}  {img}",
            name = s.container_name,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
            img = s.image,
        ),
        Engine::Postgres => format!(
            "{cli} run -d \\\n  --name {name} \\\n  -p 127.0.0.1:{port}:5432 \\\n  -e POSTGRES_PASSWORD='{pw}' \\\n  -e POSTGRES_DB='{db}' \\\n{vol_line}  {img}",
            name = s.container_name,
            port = s.port,
            pw = TEMPLATE_PASS,
            db = s.db_name,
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
    let s = resolve_spec(req, false)?;
    let mut notes = Vec::new();
    if s.runtime.is_container() {
        notes.push(format!("Dipetakan ke 127.0.0.1:{} (port terpisah) agar berjalan side-by-side tanpa mengganggu server lama.", s.port));
        match (s.storage_mode, s.storage_source.as_deref()) {
            (StorageMode::Volume, Some(vol)) => {
                notes.push(format!(
                    "Penyimpanan memakai Named Volume `{vol}` → `{}` (data tetap tersimpan meski container dihapus).",
                    s.data_dir
                ));
            }
            (StorageMode::Bind, Some(path)) => {
                notes.push(format!(
                    "Penyimpanan memakai Bind Mount `{path}` → `{}` (folder host langsung untuk backup/inspeksi mudah).",
                    s.data_dir
                ));
            }
            _ => {
                notes.push("Mode Ephemeral (tanpa volume): data bersifat sementara dan akan hilang bila container dihapus.".into());
            }
        }
        if s.runtime == RuntimeKind::Podman {
            notes.push("Podman berjalan rootless secara default (`podman compose up -d`). Di host Linux ber-SELinux, tambahkan `:Z` bila memakai Bind Mount.".into());
        }
        notes.push("Untuk pemakaian produksi atau Compose, ganti password placeholder sebelum container dijalankan.".into());
    } else {
        notes.push(format!(
            "Mode Native OS: pasang {} {} langsung via manajer paket OS di atas (disarankan port terpisah {} bila berjalan berdampingan).",
            s.label, s.version, s.port
        ));
        notes.push(format!("Buat database awal `{}` lalu tambahkan profil koneksinya di TautDB setelah layanan aktif.", s.db_name));
    }
    notes.push(
        "Setelah server tujuan aktif, pindahkan data via Clone Database atau Transfer Lintas Engine — server lama hanya dibaca.".into(),
    );

    let compose_yaml = build_compose_yaml(&s);
    let run_cmd = build_run_cmd(&s);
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
        runtime: s.runtime.slug().into(),
        runtime_label: s.runtime.label().into(),
        storage_mode: s.storage_mode.slug().into(),
        storage_source: s.storage_source.clone(),
        data_dir: s.data_dir.into(),
        compose_yaml,
        docker_run: run_cmd.clone(),
        run_cmd,
        os_guides: build_os_guides(&s),
        notes,
    })
}

fn find_in_path(bin_name: &str) -> Option<String> {
    let path_env = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_env) {
        let p = dir.join(bin_name);
        if p.is_file() {
            return Some(p.to_string_lossy().to_string());
        }
    }
    None
}

fn runtime_bin(rt: RuntimeKind) -> String {
    if !rt.is_container() {
        return String::new();
    }
    let lookup_name = if cfg!(windows) { format!("{}.exe", rt.cli_name()) } else { rt.cli_name().to_string() };
    if let Some(found) = find_in_path(&lookup_name) {
        return found;
    }
    #[cfg(not(windows))]
    if let Some(home) = dirs::home_dir() {
        let rels: &[&str] = match rt {
            RuntimeKind::Docker => &[".kiri/bin/docker", ".orbstack/bin/docker", ".rd/bin/docker"],
            RuntimeKind::Podman => &[".local/bin/podman"],
            RuntimeKind::NativeOs => &[],
        };
        for rel in rels {
            let p = home.join(rel);
            if p.is_file() {
                return p.to_string_lossy().to_string();
            }
        }
    }
    #[cfg(windows)]
    {
        let candidates: &[&str] = match rt {
            RuntimeKind::Docker => &[r"C:\Program Files\Docker\Docker\resources\bin\docker.exe"],
            RuntimeKind::Podman => &[r"C:\Program Files\RedHat\Podman\podman.exe"],
            RuntimeKind::NativeOs => &[],
        };
        for p in candidates {
            if Path::new(p).is_file() {
                return (*p).to_string();
            }
        }
        lookup_name
    }
    #[cfg(not(windows))]
    {
        let candidates: &[&str] = match rt {
            RuntimeKind::Docker => &[
                "/Applications/Kiri.app/Contents/Resources/bin/docker",
                "/opt/homebrew/bin/docker",
                "/usr/local/bin/docker",
                "/Applications/Docker.app/Contents/Resources/bin/docker",
            ],
            RuntimeKind::Podman => &["/opt/homebrew/bin/podman", "/opt/podman/bin/podman", "/usr/local/bin/podman", "/usr/bin/podman"],
            RuntimeKind::NativeOs => &[],
        };
        for p in candidates {
            if Path::new(p).is_file() {
                return (*p).to_string();
            }
        }
        rt.cli_name().to_string()
    }
}

/// Periksa ketersediaan Docker CLI/daemon lokal beserta container berawalan `ads-lts-`.
pub fn docker_status() -> DockerStatus {
    runtime_status(None)
}

/// Periksa ketersediaan runtime container (`docker` atau `podman`) beserta container `ads-lts-*`.
pub fn runtime_status(runtime_opt: Option<&str>) -> DockerStatus {
    let rt = match RuntimeKind::parse(runtime_opt) {
        Ok(r) => r,
        Err(e) => {
            return DockerStatus {
                available: false,
                runtime: runtime_opt.unwrap_or("docker").to_string(),
                runtime_label: "Unknown".into(),
                server_version: None,
                error: Some(e),
                containers: Vec::new(),
            };
        }
    };
    if !rt.is_container() {
        return DockerStatus {
            available: false,
            runtime: rt.slug().into(),
            runtime_label: rt.label().into(),
            server_version: None,
            error: Some("Mode Native OS tidak menggunakan container — ikuti panduan Repo Resmi OS di atas.".into()),
            containers: Vec::new(),
        };
    }

    let bin = runtime_bin(rt);
    let label = rt.label();
    let ver = crate::bg_cmd(&bin).args(["version", "--format", "{{.Server.Version}}"]).output();
    let out = match ver {
        Ok(o) => o,
        Err(e) => {
            return DockerStatus {
                available: false,
                runtime: rt.slug().into(),
                runtime_label: label.into(),
                server_version: None,
                error: Some(format!("{label} CLI tidak ditemukan ({e}). Pasang {label} atau gunakan Native OS.")),
                containers: Vec::new(),
            };
        }
    };
    let stdout_ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || stdout_ver.is_empty() || stdout_ver == "<no value>" {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let hint = if rt == RuntimeKind::Podman {
            "Daemon/mesin Podman belum aktif. Jalankan `podman machine start` terlebih dahulu.".to_string()
        } else {
            "Daemon Docker belum aktif. Buka Docker Desktop / Kiri / OrbStack terlebih dahulu.".to_string()
        };
        return DockerStatus {
            available: false,
            runtime: rt.slug().into(),
            runtime_label: label.into(),
            server_version: None,
            error: Some(if stderr.is_empty() { hint } else { format!("Daemon {label} belum siap: {stderr}") }),
            containers: Vec::new(),
        };
    }

    let ps = crate::bg_cmd(&bin)
        .args(["ps", "-a", "--filter", "name=ads-lts-", "--format", "{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Ports}}\t{{.Mounts}}"])
        .output();
    let mut containers = Vec::new();
    if let Ok(po) = ps {
        if po.status.success() {
            let text = String::from_utf8_lossy(&po.stdout);
            for line in text.lines() {
                let mut cols = line.splitn(5, '\t');
                let name = cols.next().unwrap_or("").trim().to_string();
                if !name.starts_with(CONTAINER_PREFIX) {
                    continue;
                }
                let image = cols.next().unwrap_or("").trim().to_string();
                let status = cols.next().unwrap_or("").trim().to_string();
                let ports = cols.next().unwrap_or("").trim().to_string();
                let mounts = cols.next().unwrap_or("").trim().to_string();
                let running = status.starts_with("Up") || status.starts_with("Running");
                containers.push(ManagedContainer { name, image, status, ports, mounts, running });
            }
        }
    }
    DockerStatus {
        available: true,
        runtime: rt.slug().into(),
        runtime_label: label.into(),
        server_version: Some(stdout_ver),
        error: None,
        containers,
    }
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

fn runtime_cleanup_with_logs(bin: &str, container_name: &str) -> String {
    let logs = crate::bg_cmd(bin)
        .args(["logs", "--tail", "30", container_name])
        .output()
        .ok()
        .map(|o| {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let stderr = String::from_utf8_lossy(&o.stderr);
            format!("{stdout}{stderr}").trim().to_string()
        })
        .unwrap_or_default();
    let _ = crate::bg_cmd(bin).args(["rm", "-f", container_name]).output();
    logs
}

fn container_is_running(bin: &str, container_name: &str) -> bool {
    crate::bg_cmd(bin)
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

/// Jalankan container staging LTS lokal (Docker), tunggu siap, dan opsional simpan koneksinya.
pub fn docker_start(req: &DockerStartReq, emit: &dyn Fn(crate::transfer::Progress)) -> Result<DockerStartResult, String> {
    runtime_start(req, emit)
}

/// Jalankan container staging LTS lokal via Docker atau Podman (dengan pilihan Named Volume,
/// Bind Mount folder host, atau Ephemeral), tunggu hingga siap dikoneksi, dan opsional simpan profilnya.
pub fn runtime_start(req: &DockerStartReq, emit: &dyn Fn(crate::transfer::Progress)) -> Result<DockerStartResult, String> {
    let report = |done: u64, total: u64, msg: String| {
        emit(crate::transfer::Progress { job: String::new(), stage: "provision".into(), done, total, message: msg });
    };
    let plan_req = ProvisionReq {
        engine: req.engine.clone(),
        version: req.version.clone(),
        port: req.port,
        container_name: req.container_name.clone(),
        db_name: req.db_name.clone(),
        runtime: req.runtime.clone(),
        storage_mode: req.storage_mode.clone(),
        volume_name: req.volume_name.clone(),
        bind_path: req.bind_path.clone(),
    };
    let s = resolve_spec(&plan_req, true)?;
    if !s.runtime.is_container() {
        return Err("Mode Native OS tidak menjalankan container — silakan pasang langsung memakai panduan Repo Resmi OS.".into());
    }
    let st = runtime_status(Some(s.runtime.slug()));
    if !st.available {
        return Err(st.error.unwrap_or_else(|| format!("{} belum tersedia.", s.runtime.label())));
    }
    if st.containers.iter().any(|c| c.name == s.container_name) {
        return Err(format!("Container `{}` sudah ada. Hentikan/hapus dulu atau gunakan nama lain.", s.container_name));
    }
    ensure_port_free(s.port)?;

    let bin = runtime_bin(s.runtime);
    let rt_label = s.runtime.label();

    if s.storage_mode == StorageMode::Bind {
        if let Some(ref host_dir) = s.storage_source {
            std::fs::create_dir_all(host_dir).map_err(|e| format!("Gagal menyiapkan folder Bind Mount `{host_dir}`: {e}"))?;
        }
    }

    let has_img = crate::bg_cmd(&bin).args(["image", "inspect", &s.image]).output().map(|o| o.status.success()).unwrap_or(false);
    if !has_img {
        report(0, 0, format!("Mengunduh image {rt_label} {} (pertama kali ±400–600 MB, mohon tunggu)…", s.image));
        let pull = crate::bg_cmd(&bin).args(["pull", &s.image]).output().map_err(|e| format!("Gagal mengunduh image {}: {e}", s.image))?;
        if !pull.status.success() {
            let stderr = String::from_utf8_lossy(&pull.stderr).trim().to_string();
            return Err(format!("Gagal mengunduh image `{}`: {stderr}", s.image));
        }
    }

    report(0, 90, format!("Menjalankan container `{}` ({rt_label}) di 127.0.0.1:{}…", s.container_name, s.port));
    let password = generate_password();
    let port_map = format!("127.0.0.1:{}:{}", s.port, s.container_port);
    let mut args = vec!["run".to_string(), "-d".to_string(), "--name".to_string(), s.container_name.clone(), "-p".to_string(), port_map];
    match (s.storage_mode, s.storage_source.as_deref()) {
        (StorageMode::Volume, Some(vol)) => {
            args.extend(["-v".into(), format!("{vol}:{}", s.data_dir)]);
        }
        (StorageMode::Bind, Some(host_dir)) => {
            args.extend(["-v".into(), format!("{host_dir}:{}", s.data_dir)]);
        }
        _ => {}
    }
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

    let run = crate::bg_cmd(&bin).args(&args).output().map_err(|e| format!("Gagal menjalankan {} run: {e}", s.runtime.cli_name()))?;
    if !run.status.success() {
        let stderr = String::from_utf8_lossy(&run.stderr).trim().to_string();
        return Err(format!("Gagal memulai container `{}`: {stderr}", s.container_name));
    }

    let storage_summary = match (s.storage_mode, s.storage_source.as_deref()) {
        (StorageMode::Volume, Some(vol)) => format!("Volume: {vol} → {}", s.data_dir),
        (StorageMode::Bind, Some(host_dir)) => format!("Bind Mount: {host_dir} → {}", s.data_dir),
        _ => "Ephemeral (tanpa volume persisten)".into(),
    };

    let conn = ConnConfig {
        id: String::new(),
        name: req
            .connection_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| n.to_string())
            .unwrap_or_else(|| format!("Target LTS {} {} ({rt_label})", s.label, s.version)),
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
        if !container_is_running(&bin, &s.container_name) {
            let logs = runtime_cleanup_with_logs(&bin, &s.container_name);
            return Err(format!(
                "Container `{}` berhenti sebelum siap menerima koneksi. {last_err}{}",
                s.container_name,
                if logs.is_empty() { String::new() } else { format!("\nLog terakhir:\n{logs}") }
            ));
        }
        let elapsed = started.elapsed().as_secs().min(90);
        if Instant::now() >= deadline {
            let logs = runtime_cleanup_with_logs(&bin, &s.container_name);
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
        runtime: s.runtime.slug().into(),
        storage_mode: s.storage_mode.slug().into(),
        storage_summary,
        saved_connection,
        server_info,
    })
}

/// Hentikan dan hapus container staging LTS milik aplikasi (`ads-lts-*`) via Docker.
pub fn docker_stop(container_name: &str) -> Result<String, String> {
    runtime_stop(container_name, None)
}

/// Hentikan dan hapus container staging LTS milik aplikasi (`ads-lts-*`) tanpa menghapus volume/bind host.
pub fn runtime_stop(container_name: &str, runtime_opt: Option<&str>) -> Result<String, String> {
    let clean = validate_container_name(container_name)?;
    let rt = RuntimeKind::parse(runtime_opt)?;
    if !rt.is_container() {
        return Err("Mode Native OS tidak mengelola container.".into());
    }
    let bin = runtime_bin(rt);
    let out =
        crate::bg_cmd(&bin).args(["rm", "-f", &clean]).output().map_err(|e| format!("Gagal menjalankan {} rm: {e}", rt.cli_name()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("Gagal menghentikan container `{clean}`: {stderr}"));
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn generates_plans_for_supported_engines() {
        let maria = plan(&ProvisionReq { engine: "mariadb".into(), ..Default::default() }).unwrap();
        assert_eq!(maria.engine, "mariadb");
        assert_eq!(maria.runtime, "docker");
        assert_eq!(maria.storage_mode, "volume");
        assert_eq!(maria.data_dir, "/var/lib/mysql");
        assert_eq!(maria.port, 3307);
        assert!(maria.compose_yaml.contains("127.0.0.1:3307:3306"));
        assert!(maria.compose_yaml.contains("image: mariadb:11.4"));
        assert!(maria.compose_yaml.contains("ads_lts_mariadb_11_4_data:/var/lib/mysql"));
        assert!(maria.compose_yaml.contains("\nvolumes:\n  ads_lts_mariadb_11_4_data:"));
        assert!(maria.docker_run.contains("MARIADB_ROOT_PASSWORD"));
        assert!(maria.docker_run.contains("-v ads_lts_mariadb_11_4_data:/var/lib/mysql"));
        assert_eq!(maria.os_guides.len(), 3);

        let mysql = plan(&ProvisionReq { engine: "mysql".into(), ..Default::default() }).unwrap();
        assert_eq!(mysql.image, "mysql:8.4");
        assert_eq!(mysql.port, 3308);
        assert!(mysql.compose_yaml.contains("MYSQL_ROOT_PASSWORD"));

        let pg = plan(&ProvisionReq { engine: "postgres".into(), ..Default::default() }).unwrap();
        assert_eq!(pg.image, "postgres:17");
        assert_eq!(pg.port, 5433);
        assert_eq!(pg.db_user, "postgres");
        assert_eq!(pg.data_dir, "/var/lib/postgresql/data");
        assert!(pg.compose_yaml.contains("127.0.0.1:5433:5432"));
        assert!(pg.compose_yaml.contains("POSTGRES_PASSWORD"));
    }

    #[test]
    fn supports_podman_native_and_storage_modes() {
        let pod_bind = plan(&ProvisionReq {
            engine: "mariadb".into(),
            runtime: Some("podman".into()),
            storage_mode: Some("bind".into()),
            bind_path: Some("/Volumes/Data/mariadb114".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(pod_bind.runtime, "podman");
        assert_eq!(pod_bind.storage_mode, "bind");
        assert_eq!(pod_bind.storage_source.as_deref(), Some("/Volumes/Data/mariadb114"));
        assert!(pod_bind.compose_yaml.contains("\"/Volumes/Data/mariadb114:/var/lib/mysql\""));
        assert!(!pod_bind.compose_yaml.contains("\nvolumes:\n"));
        assert!(pod_bind.run_cmd.starts_with("podman run -d "));
        assert!(pod_bind.run_cmd.contains("-v '/Volumes/Data/mariadb114:/var/lib/mysql'"));

        let eph = plan(&ProvisionReq { engine: "mysql".into(), storage_mode: Some("ephemeral".into()), ..Default::default() }).unwrap();
        assert_eq!(eph.storage_mode, "ephemeral");
        assert!(eph.storage_source.is_none());
        assert!(!eph.compose_yaml.contains("volumes:"));
        assert!(!eph.run_cmd.contains(" -v "));

        let native = plan(&ProvisionReq { engine: "postgres".into(), runtime: Some("native_os".into()), ..Default::default() }).unwrap();
        assert_eq!(native.runtime, "native_os");
        assert!(native.compose_yaml.is_empty());
        assert!(native.run_cmd.is_empty());
        assert_eq!(native.os_guides.len(), 3);

        assert_eq!(container_data_dir(Engine::Postgres, "17"), "/var/lib/postgresql/data");
        assert_eq!(container_data_dir(Engine::Postgres, "18"), "/var/lib/postgresql");
    }

    #[test]
    fn rejects_invalid_inputs_and_sqlite() {
        assert!(plan(&ProvisionReq { engine: "sqlite".into(), ..Default::default() }).is_err());
        assert!(plan(&ProvisionReq { engine: "mariadb".into(), runtime: Some("lxc".into()), ..Default::default() }).is_err());
        assert!(plan(&ProvisionReq { engine: "mariadb".into(), storage_mode: Some("nfs".into()), ..Default::default() }).is_err());
        assert!(validate_version("11.4; rm -rf /").is_err());
        assert!(validate_version("11..4").is_err());
        assert!(validate_version("11.4").is_ok());

        assert!(validate_port(80).is_err());
        assert!(validate_port(3307).is_ok());

        assert!(validate_container_name("mariadb-prod").is_err());
        assert!(validate_container_name("ads-lts-bad name").is_err());
        assert!(validate_container_name("ads-lts-mariadb-11-4").is_ok());
        assert!(docker_stop("production-db").is_err());

        assert!(validate_volume_name("-badvol").is_err());
        assert!(validate_volume_name("x").is_err());
        assert!(validate_volume_name("vol;rm").is_err());
        assert!(validate_volume_name("tautdb_vol.01").is_ok());

        assert!(validate_bind_path("", false).is_err());
        assert!(validate_bind_path("/tmp/../etc", true).is_err());
        assert!(validate_bind_path("/tmp/a:ro", true).is_err());
        assert!(validate_bind_path("./relative/dir", true).is_err());
        assert!(validate_bind_path("/", true).is_err());
        assert!(validate_bind_path("/etc", true).is_err());
        assert!(validate_bind_path("/System/Library", true).is_err());
        // Path gaya Unix hanya absolut di host non-Windows; di Windows absolut butuh huruf drive.
        #[cfg(not(windows))]
        assert_eq!(validate_bind_path("/Volumes/Data/db/", true).unwrap(), "/Volumes/Data/db");
        #[cfg(windows)]
        assert!(validate_bind_path("/Volumes/Data/db/", true).is_err());
        assert_eq!(validate_bind_path(r"C:\data\mariadb", true).unwrap(), r"C:\data\mariadb");
        assert_eq!(validate_bind_path("D:/tautdb/pg/", true).unwrap(), "D:/tautdb/pg");
        assert!(validate_bind_path(r"C:\data:ro", true).is_err());
        assert!(validate_bind_path(r"C:\data\..\secret", true).is_err());
        assert!(validate_bind_path(r"C:\", true).is_err());
        assert!(validate_bind_path(r"C:\Windows\System32", true).is_err());
        assert!(validate_bind_path(r"C:\Program Files\db", true).is_err());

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

    #[test]
    fn it_provision_live_storage_modes() {
        if std::env::var("TAUTDB_PROVISION_IT").is_err() {
            return;
        }
        struct Guard {
            bin: String,
            containers: Vec<String>,
            volumes: Vec<String>,
            dirs: Vec<std::path::PathBuf>,
        }
        impl Drop for Guard {
            fn drop(&mut self) {
                for c in &self.containers {
                    let _ = Command::new(&self.bin).args(["rm", "-f", c]).output();
                }
                for v in &self.volumes {
                    let _ = Command::new(&self.bin).args(["volume", "rm", "-f", v]).output();
                }
                for d in &self.dirs {
                    let _ = std::fs::remove_dir_all(d);
                }
            }
        }

        let native_st = runtime_status(Some("native_os"));
        assert!(!native_st.available);
        assert_eq!(native_st.runtime, "native_os");

        let st = runtime_status(Some("docker"));
        assert!(st.available, "Docker runtime tidak aktif: {:?}", st.error);
        let bin = runtime_bin(RuntimeKind::Docker);
        let bind_dir = std::env::temp_dir().join("tautdb-it-bind-mount");
        let _ = std::fs::remove_dir_all(&bind_dir);

        let guard = Guard {
            bin: bin.clone(),
            containers: vec!["ads-lts-it-vol".into(), "ads-lts-it-bind".into(), "ads-lts-it-eph".into()],
            volumes: vec!["ads_lts_it_vol_data".into()],
            dirs: vec![bind_dir.clone()],
        };
        for c in &guard.containers {
            let _ = Command::new(&bin).args(["rm", "-f", c]).output();
        }
        let _ = Command::new(&bin).args(["volume", "rm", "-f", "ads_lts_it_vol_data"]).output();

        let noop = |_p: crate::transfer::Progress| {};

        // 1. Named Volume
        let res_vol = runtime_start(
            &DockerStartReq {
                engine: "mariadb".into(),
                version: Some("11".into()),
                port: Some(13381),
                container_name: Some("ads-lts-it-vol".into()),
                db_name: Some("it_vol_db".into()),
                runtime: Some("docker".into()),
                storage_mode: Some("volume".into()),
                volume_name: Some("ads_lts_it_vol_data".into()),
                save_connection: Some(false),
                ..Default::default()
            },
            &noop,
        )
        .expect("Named Volume container start gagal");
        assert_eq!(res_vol.storage_mode, "volume");
        assert!(res_vol.storage_summary.contains("ads_lts_it_vol_data"));
        let st_vol = runtime_status(Some("docker"));
        let c_vol = st_vol.containers.iter().find(|c| c.name == "ads-lts-it-vol").expect("container vol tidak tampil di status");
        assert!(c_vol.running);
        runtime_stop("ads-lts-it-vol", Some("docker")).expect("stop vol gagal");
        let vol_inspect = Command::new(&bin).args(["volume", "inspect", "ads_lts_it_vol_data"]).output().unwrap();
        assert!(vol_inspect.status.success(), "Named Volume ikut terhapus saat stop!");

        // 2. Bind Mount (folder host otomatis dibuat + data database nyata tertulis di host)
        let bind_str = bind_dir.to_string_lossy().to_string();
        let res_bind = runtime_start(
            &DockerStartReq {
                engine: "mariadb".into(),
                version: Some("11".into()),
                port: Some(13382),
                container_name: Some("ads-lts-it-bind".into()),
                db_name: Some("it_bind_db".into()),
                runtime: Some("docker".into()),
                storage_mode: Some("bind".into()),
                bind_path: Some(bind_str.clone()),
                save_connection: Some(false),
                ..Default::default()
            },
            &noop,
        )
        .expect("Bind Mount container start gagal");
        assert_eq!(res_bind.storage_mode, "bind");
        assert!(res_bind.storage_summary.contains(&bind_str));
        assert!(bind_dir.join("it_bind_db").is_dir(), "Direktori database di Bind Mount host tidak terbentuk: {bind_dir:?}");
        runtime_stop("ads-lts-it-bind", Some("docker")).expect("stop bind gagal");
        assert!(bind_dir.join("it_bind_db").is_dir(), "Folder Bind Mount host ikut terhapus saat container distop!");

        // 3. Ephemeral
        let res_eph = runtime_start(
            &DockerStartReq {
                engine: "mariadb".into(),
                version: Some("11".into()),
                port: Some(13383),
                container_name: Some("ads-lts-it-eph".into()),
                db_name: Some("it_eph_db".into()),
                runtime: Some("docker".into()),
                storage_mode: Some("ephemeral".into()),
                save_connection: Some(false),
                ..Default::default()
            },
            &noop,
        )
        .expect("Ephemeral container start gagal");
        assert_eq!(res_eph.storage_mode, "ephemeral");
        runtime_stop("ads-lts-it-eph", Some("docker")).expect("stop eph gagal");

        drop(guard);
    }
}
