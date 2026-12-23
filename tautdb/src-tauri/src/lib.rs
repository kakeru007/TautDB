//! TautDB — backend.
//! `run()` menjalankan aplikasi Tauri. `dispatch()` mengekspos command yang sama untuk
//! bridge pengujian UI (examples/ui_bridge.rs) sehingga UI bisa diuji end-to-end terhadap backend asli.

// Paling atas: makro `tr!` harus sudah terdefinisi sebelum modul lain dideklarasikan.
#[macro_use]
pub mod i18n;

pub mod audit;
pub mod audit_pg;
pub mod clone;
pub mod clone_pg;
pub mod clone_pg_objs;
pub mod db;
pub mod designer;
pub mod designer_pg;
pub mod diff;
pub mod diff_pg;
pub mod driver;
pub mod dump;
pub mod dump_pg;
pub mod erd;
pub mod find;
pub mod grid;
#[cfg(test)]
mod it_pg_audit_tests;
#[cfg(test)]
mod it_pg_clone_tests;
#[cfg(test)]
mod it_pg_designer_tests;
#[cfg(test)]
mod it_pg_diff_tests;
#[cfg(test)]
mod it_pg_dump_tests;
#[cfg(test)]
mod it_pg_merge_tests;
#[cfg(test)]
mod it_pg_objects_tests;
#[cfg(test)]
mod it_pg_seq_tests;
#[cfg(test)]
mod it_pg_tests;
#[cfg(test)]
mod it_tests;
pub mod lifecycle;
pub mod lock;
pub mod merge;
pub mod merge_pg;
pub mod monitor;
pub mod multi;
pub mod objcopy;
pub mod objects;
pub mod objects_pg;
pub mod pipeline;
pub mod provision;
pub mod query;
pub mod serverinfo;
pub mod ssh;
pub mod store;
pub mod tabular;
pub mod transfer;
#[cfg(any(target_os = "macos", windows))]
pub mod updater;
pub mod xtransfer;

use serde::de::DeserializeOwned;
use serde_json::Value as JsonValue;
use std::sync::atomic::{AtomicBool, Ordering};
use store::ConnConfig;

/// Buat `std::process::Command` latar belakang tanpa memunculkan jendela konsol di Windows.
pub(crate) fn bg_cmd(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Hanya satu pekerjaan besar (transfer / clone / gabung / export / import) yang boleh berjalan sekaligus.
static BUSY: AtomicBool = AtomicBool::new(false);

/// Ada transfer/clone/dump yang sedang berjalan?
pub fn api_busy() -> bool {
    BUSY.load(Ordering::SeqCst)
}

struct BusyGuard;
impl BusyGuard {
    fn acquire() -> Result<Self, String> {
        if BUSY.swap(true, Ordering::SeqCst) {
            return Err("Masih ada proses transfer/clone yang berjalan. Tunggu selesai atau batalkan dulu.".into());
        }
        transfer::CANCEL.store(false, Ordering::SeqCst);
        Ok(BusyGuard)
    }
}
impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
        db::clear_running();
    }
}

// ---------------------------------------------------------------- Implementasi (sinkron)

pub mod api {
    use super::*;

    pub fn test_connection(conn: ConnConfig) -> Result<JsonValue, String> {
        let mut c = conn;
        c.engine = store::normalize_engine(&c.engine)?.into();
        if c.pass.is_empty() && !c.id.is_empty() && c.engine != "sqlite" {
            c.pass = store::get_password(&c.id)?;
        }
        if c.ssh_enabled && c.ssh_pass.is_empty() && !c.id.is_empty() && c.engine != "sqlite" {
            c.ssh_pass = store::secret_get(&store::ssh_secret_key(&c.id))?;
        }
        if c.engine != "sqlite" {
            store::validate_tls(&c)?;
            if c.ssh_enabled {
                ssh::validate_ssh(&c)?;
            }
        }
        let res = driver::test_connection(&c);
        if c.id.is_empty() && c.ssh_enabled {
            ssh::close_tunnel("__test__");
        }
        res
    }

    pub fn server_info(conn_id: &str) -> Result<db::ServerInfo, String> {
        driver::server_info(&store::get(conn_id)?)
    }
    pub fn list_databases(conn_id: &str) -> Result<Vec<String>, String> {
        driver::databases(&store::get(conn_id)?)
    }
    pub fn list_tables(conn_id: &str, db_name: &str) -> Result<Vec<db::TableInfo>, String> {
        driver::tables(&store::get(conn_id)?, db_name)
    }
    pub fn list_columns(conn_id: &str, db_name: &str, table: &str) -> Result<Vec<db::ColInfo>, String> {
        driver::columns(&store::get(conn_id)?, db_name, table)
    }

    pub fn run_transfer(spec: transfer::TransferSpec, emit: &dyn Fn(transfer::Progress)) -> Result<transfer::Report, String> {
        let _g = BusyGuard::acquire()?;
        Ok(transfer::execute(&spec, "transfer", emit))
    }
    pub fn run_pipeline(spec: pipeline::PipelineRunSpec, emit: &dyn Fn(transfer::Progress)) -> Result<pipeline::PipelineReport, String> {
        let _g = BusyGuard::acquire()?;
        pipeline::run(&spec, "pipeline", emit)
    }
    pub fn run_multi(spec: multi::MultiSpec, emit: &dyn Fn(transfer::Progress)) -> Result<pipeline::PipelineReport, String> {
        let _g = BusyGuard::acquire()?;
        multi::run(&spec, "multi", emit)
    }
    pub fn run_clone(spec: clone::CloneSpec, emit: &dyn Fn(transfer::Progress)) -> Result<clone::CloneReport, String> {
        let _g = BusyGuard::acquire()?;
        Ok(clone::run(&spec, "clone", emit))
    }
    pub fn run_merge(spec: merge::MergeSpec, emit: &dyn Fn(transfer::Progress)) -> Result<clone::CloneReport, String> {
        let _g = BusyGuard::acquire()?;
        Ok(merge::run(&spec, "merge", emit))
    }
    pub fn run_export(spec: dump::ExportSpec, emit: &dyn Fn(transfer::Progress)) -> Result<dump::DumpReport, String> {
        let _g = BusyGuard::acquire()?;
        dump::export(&spec, "export", emit)
    }
    pub fn run_import(spec: dump::ImportSpec, emit: &dyn Fn(transfer::Progress)) -> Result<dump::DumpReport, String> {
        let _g = BusyGuard::acquire()?;
        dump::import(&spec, "import", emit)
    }
    pub fn export_table_tabular(
        spec: tabular::ExportTableReq,
        emit: &dyn Fn(transfer::Progress),
    ) -> Result<tabular::TabularExportResult, String> {
        let _g = BusyGuard::acquire()?;
        tabular::export_table(&spec, emit)
    }
    pub fn import_tabular(spec: tabular::ImportRunReq, emit: &dyn Fn(transfer::Progress)) -> Result<tabular::TabularImportResult, String> {
        let _g = BusyGuard::acquire()?;
        tabular::import_run(&spec, emit)
    }
    pub fn apply_schema_sync(spec: diff::SyncReq) -> Result<diff::SyncResult, String> {
        let _g = BusyGuard::acquire()?;
        diff::apply_sync(&spec)
    }
    pub fn cancel_job() {
        transfer::CANCEL.store(true, Ordering::SeqCst);
        std::thread::spawn(db::kill_running);
        std::thread::spawn(xtransfer::cancel_running);
    }
}

fn arg<T: DeserializeOwned>(args: &JsonValue, key: &str) -> Result<T, String> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(JsonValue::Null)).map_err(|e| format!("Argumen '{key}' tidak valid: {e}"))
}

fn ok<T: serde::Serialize>(v: Result<T, String>) -> Result<JsonValue, String> {
    v.and_then(|x| serde_json::to_value(x).map_err(|e| e.to_string()))
}

/// Pemanggil generik (nama command + argumen camelCase seperti dari `invoke` di frontend).
pub fn dispatch(cmd: &str, a: &JsonValue, emit: &dyn Fn(transfer::Progress)) -> Result<JsonValue, String> {
    // Saat terkunci, hanya perintah buka kunci yang dilayani — bukan sekadar disembunyikan di tampilan.
    // `set_lang` tetap dilayani: mengganti bahasa di layar kunci tidak membuka akses apa pun.
    if lock::is_locked() && !matches!(cmd, "lock_status" | "unlock" | "set_lang") {
        return Err("LOCKED: Aplikasi terkunci. Buka kunci dengan Touch ID atau password.".into());
    }
    match cmd {
        "set_lang" => ok(Ok(i18n::set_lang(&arg::<String>(a, "lang")?))),
        "lock_status" => ok(Ok(lock::status())),
        "unlock" => ok(lock::unlock(arg(a, "password")?).map(|_| lock::status())),
        "lock_now" => ok(lock::lock().map(|_| lock::status())),
        "lock_configure" => ok(lock::configure(arg(a, "enabled")?, arg(a, "idleMinutes")?, arg(a, "password")?)),
        "lock_set_password" => ok(lock::set_password(arg(a, "newPassword")?, arg(a, "current")?)),
        "list_connections" => ok(Ok(store::list())),
        "save_connection" => ok(store::save(arg(a, "conn")?)),
        "delete_connection" => ok(store::delete(&arg::<String>(a, "id")?)),
        "test_connection" => api::test_connection(arg(a, "conn")?),
        "engine_capabilities" => ok(Ok(driver::Engine::from_str_loose(&arg::<String>(a, "engine")?).capabilities())),
        "server_info" => ok(api::server_info(&arg::<String>(a, "connId")?)),
        "server_detail" => ok(serverinfo::detail(&arg::<String>(a, "connId")?)),
        "lifecycle_status" => ok(Ok(lifecycle::status())),
        "lifecycle_refresh" => ok(lifecycle::refresh(arg::<Option<String>>(a, "url")?.as_deref())),
        "lifecycle_reset" => ok(lifecycle::reset()),
        "provision_plan" => ok(provision::plan(&arg(a, "spec")?)),
        "provision_docker_status" => ok(Ok(provision::runtime_status(arg::<Option<String>>(a, "runtime")?.as_deref()))),
        "provision_docker_start" => ok(provision::runtime_start(&arg(a, "spec")?, emit)),
        "provision_docker_stop" => {
            ok(provision::runtime_stop(&arg::<String>(a, "containerName")?, arg::<Option<String>>(a, "runtime")?.as_deref()))
        }
        "list_databases" => ok(api::list_databases(&arg::<String>(a, "connId")?)),
        "list_tables" => ok(api::list_tables(&arg::<String>(a, "connId")?, &arg::<String>(a, "dbName")?)),
        "distinct_values" => ok(transfer::distinct_values(
            &arg::<String>(a, "connId")?,
            &arg::<String>(a, "dbName")?,
            &arg::<String>(a, "table")?,
            &arg::<String>(a, "column")?,
            arg(a, "limit")?,
        )),
        "list_columns" => ok(api::list_columns(&arg::<String>(a, "connId")?, &arg::<String>(a, "dbName")?, &arg::<String>(a, "table")?)),
        "audit_upgrade" => {
            ok(audit::run(&arg::<String>(a, "srcConn")?, &arg::<Vec<String>>(a, "dbs")?, arg::<Option<String>>(a, "tgtConn")?.as_deref()))
        }
        "preflight_transfer" => ok(transfer::preflight(&arg(a, "spec")?, arg(a, "deep")?)),
        "transfer_export_skipped" => ok(transfer::export_skipped(
            &arg(a, "spec")?,
            &arg::<String>(a, "path")?,
            arg::<Option<bool>>(a, "overwrite")?.unwrap_or(false),
        )),
        "run_transfer" => {
            let spec: transfer::TransferSpec = arg(a, "spec")?;
            store::require_writable(&spec.tgt_conn, "transfer data")?;
            ok(api::run_transfer(spec, emit))
        }
        "transfer_saved_list" => ok(Ok(transfer::saved_list())),
        "transfer_saved_save" => ok(transfer::saved_save(arg(a, "mapping")?)),
        "transfer_saved_delete" => ok(transfer::saved_delete(&arg::<String>(a, "id")?)),
        "transfer_saved_rename" => ok(transfer::saved_rename(&arg::<String>(a, "id")?, &arg::<String>(a, "name")?)),
        "transfer_saved_export" => ok(transfer::saved_export(&arg::<Vec<String>>(a, "ids")?, &arg::<String>(a, "path")?)),
        "transfer_saved_import" => ok(transfer::saved_import(&arg::<String>(a, "path")?)),
        "pipeline_list" => ok(Ok(pipeline::list())),
        "pipeline_save" => ok(pipeline::save(arg(a, "pipeline")?)),
        "pipeline_delete" => ok(pipeline::delete(&arg::<String>(a, "id")?)),
        "preflight_pipeline" => ok(pipeline::preflight(&arg(a, "req")?, emit)),
        "run_pipeline" => ok(api::run_pipeline(arg(a, "spec")?, emit)),
        "multi_plan" => ok(multi::plan(&arg(a, "req")?)),
        "preflight_multi" => ok(multi::preflight(&arg(a, "spec")?, emit)),
        "run_multi" => {
            let spec: multi::MultiSpec = arg(a, "spec")?;
            store::require_writable(&spec.tgt_conn, "data transfer")?;
            ok(api::run_multi(spec, emit))
        }
        "run_clone" => {
            let spec: clone::CloneSpec = arg(a, "spec")?;
            store::require_writable(&spec.tgt_conn, "clone database")?;
            ok(api::run_clone(spec, emit))
        }
        "preflight_merge" => ok(merge::preflight(&arg(a, "spec")?)),
        "run_merge" => {
            let spec: merge::MergeSpec = arg(a, "spec")?;
            store::require_writable(&spec.tgt_conn, "gabung database")?;
            ok(api::run_merge(spec, emit))
        }
        "export_db" => ok(api::run_export(arg(a, "spec")?, emit)),
        "import_preview" => ok(dump::import_preview(&arg(a, "spec")?)),
        "import_db" => {
            let spec: dump::ImportSpec = arg(a, "spec")?;
            store::require_writable(&spec.conn, "import SQL")?;
            ok(api::run_import(spec, emit))
        }
        "default_export_dir" => {
            ok(Ok(dirs::download_dir().or_else(dirs::home_dir).map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()))
        }
        "cancel_job" => {
            api::cancel_job();
            Ok(JsonValue::Null)
        }
        "list_reports" => ok(Ok(store::list_reports())),
        "read_report" => store::read_report(&arg::<String>(a, "file")?),
        "reports_dir" => ok(Ok(store::app_dir().join("reports").to_string_lossy().into_owned())),
        "designer_meta" => ok(designer::meta(&arg::<String>(a, "connId")?)),
        "designer_load" => ok(designer::load(&arg::<String>(a, "connId")?, &arg::<String>(a, "dbName")?, &arg::<String>(a, "table")?)),
        "designer_plan" => ok(designer::plan(&arg::<String>(a, "connId")?, &arg::<String>(a, "dbName")?, &arg(a, "design")?)),
        "designer_apply" => {
            let conn_id: String = arg(a, "connId")?;
            store::require_writable(&conn_id, "ubah struktur tabel")?;
            ok(designer::apply(
                &conn_id,
                &arg::<String>(a, "dbName")?,
                &arg(a, "design")?,
                &arg::<Vec<String>>(a, "expected")?,
                arg(a, "confirm")?,
            ))
        }
        "create_database" => {
            let conn_id: String = arg(a, "connId")?;
            store::require_writable(&conn_id, "buat database")?;
            ok(designer::create_database(&conn_id, &arg::<String>(a, "name")?, &arg::<String>(a, "collation")?))
        }
        "drop_database" => {
            let conn_id: String = arg(a, "connId")?;
            store::require_writable(&conn_id, "hapus database")?;
            ok(designer::drop_database(&conn_id, &arg::<String>(a, "name")?, &arg::<String>(a, "confirm")?))
        }
        "drop_table" => {
            let conn_id: String = arg(a, "connId")?;
            store::require_writable(&conn_id, "hapus tabel")?;
            ok(designer::drop_table(&conn_id, &arg::<String>(a, "dbName")?, &arg::<String>(a, "table")?, &arg::<String>(a, "confirm")?))
        }
        "show_create" => ok(designer::show_create(&arg::<String>(a, "connId")?, &arg::<String>(a, "dbName")?, &arg::<String>(a, "table")?)),
        "table_data" => ok(designer::table_data_query(&designer::TableDataReq {
            conn_id: arg(a, "connId")?,
            db_name: arg(a, "dbName")?,
            table: arg(a, "table")?,
            offset: arg(a, "offset")?,
            limit: arg(a, "limit")?,
            sort_col: arg::<Option<String>>(a, "sortCol")?.unwrap_or_default(),
            sort_dir: arg::<Option<String>>(a, "sortDir")?.unwrap_or_default(),
            filter_col: arg::<Option<String>>(a, "filterCol")?.unwrap_or_default(),
            filter_op: arg::<Option<String>>(a, "filterOp")?.unwrap_or_default(),
            filter_val: arg::<Option<String>>(a, "filterVal")?.unwrap_or_default(),
            tx_session: arg::<Option<String>>(a, "txSession")?,
        })),
        "find_in_db" => ok(find::search(&arg(a, "req")?, emit)),
        "erd_schema" => ok(store::get(&arg::<String>(a, "connId")?).and_then(|c| erd::load(&c, &arg::<String>(a, "dbName")?))),
        "erd_export_svg" => ok(erd::export_svg(&arg(a, "spec")?)),
        "export_table_tabular" => ok(api::export_table_tabular(arg(a, "spec")?, emit)),
        "export_rows_tabular" => ok(tabular::export_rows(&arg(a, "spec")?)),
        "import_tabular_preview" => ok(tabular::import_preview(&arg(a, "req")?)),
        "import_tabular_run" => {
            let spec: tabular::ImportRunReq = arg(a, "spec")?;
            store::require_writable(&spec.conn_id, "import CSV/Excel")?;
            ok(api::import_tabular(spec, emit))
        }
        "schema_diff" => ok(diff::compare(&arg(a, "req")?, emit)),
        "schema_sync_apply" => {
            let spec: diff::SyncReq = arg(a, "spec")?;
            store::require_writable(&spec.tgt_conn, "sinkronisasi skema")?;
            ok(api::apply_schema_sync(spec))
        }
        "monitor_snapshot" => ok(monitor::snapshot(&arg::<String>(a, "connId")?)),
        "monitor_kill" => {
            let req: monitor::KillReq = arg(a, "req")?;
            store::require_writable(&req.conn_id, "hentikan proses server")?;
            ok(monitor::kill(&req))
        }
        "grid_apply" => {
            let spec: grid::GridSpec = arg(a, "spec")?;
            store::require_writable(&spec.conn_id, "ubah data grid")?;
            ok(grid::apply(&spec))
        }
        "query_run" => ok(query::run_logged(&arg(a, "spec")?)),
        "tx_begin" => ok(query::begin_tx(
            &arg::<String>(a, "session")?,
            &arg::<String>(a, "connId")?,
            &arg::<Option<String>>(a, "dbName")?.unwrap_or_default(),
        )),
        "query_finish" => ok(query::finish(&arg::<String>(a, "session")?, arg(a, "commit")?)),
        "query_cancel" => {
            query::cancel(&arg::<String>(a, "session")?);
            Ok(JsonValue::Null)
        }
        "query_close" => {
            query::close(&arg::<String>(a, "session")?);
            Ok(JsonValue::Null)
        }
        "query_status" => ok(Ok(query::status(&arg::<String>(a, "session")?))),
        "query_saved_list" => ok(Ok(query::saved_list())),
        "query_saved_save" => ok(query::saved_save(arg(a, "query")?)),
        "query_saved_delete" => ok(query::saved_delete(&arg::<String>(a, "id")?)),
        "query_history" => ok(Ok(query::history())),
        "query_history_clear" => ok(query::history_clear()),
        "objects_list" => ok(objects::list(&arg::<String>(a, "connId")?, &arg::<String>(a, "dbName")?)),
        "object_ddl" => ok(objects::ddl(
            &arg::<String>(a, "connId")?,
            &arg::<String>(a, "dbName")?,
            &arg::<String>(a, "kind")?,
            &arg::<String>(a, "name")?,
        )),
        "object_save" => {
            let spec: objects::SaveSpec = arg(a, "spec")?;
            store::require_writable(&spec.conn_id, "simpan objek")?;
            ok(objects::save(&spec))
        }
        "routine_params" => ok(objects::params(
            &arg::<String>(a, "connId")?,
            &arg::<String>(a, "dbName")?,
            &arg::<String>(a, "kind")?,
            &arg::<String>(a, "name")?,
        )),
        "routine_run" => {
            let spec: objects::RoutineRunSpec = arg(a, "spec")?;
            if spec.mode != "read" {
                store::require_writable(&spec.conn_id, "jalankan routine")?;
            }
            ok(objects::run(&spec))
        }
        "object_drop" => {
            let conn_id: String = arg(a, "connId")?;
            store::require_writable(&conn_id, "hapus objek")?;
            ok(objects::drop(
                &conn_id,
                &arg::<String>(a, "dbName")?,
                &arg::<String>(a, "kind")?,
                &arg::<String>(a, "name")?,
                &arg::<String>(a, "confirm")?,
            ))
        }
        other => Err(format!("Command tidak dikenal: {other}")),
    }
}

// ---------------------------------------------------------------- Tauri

/// Satu pintu masuk untuk semua command: argumen diteruskan apa adanya ke `dispatch`,
/// pekerjaan dijalankan di thread terpisah agar UI tidak pernah membeku.
#[tauri::command]
async fn call(app: tauri::AppHandle, cmd: String, args: JsonValue) -> Result<JsonValue, String> {
    use tauri::Emitter;
    tauri::async_runtime::spawn_blocking(move || {
        let emit = |p: transfer::Progress| {
            let _ = app.emit("progress", p);
        };
        dispatch(&cmd, &args, &emit)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `cancel_job` dipisah agar tidak antre di belakang pekerjaan lain.
#[tauri::command]
fn cancel_job() {
    api::cancel_job();
}

/// Batalkan query editor tanpa antre di belakang pekerjaan lain.
#[tauri::command]
fn query_cancel(session: String) {
    std::thread::spawn(move || query::cancel(&session));
}

/// Cek pembaruan (null = sudah terbaru).
#[cfg(any(target_os = "macos", windows))]
#[tauri::command]
async fn update_check(app: tauri::AppHandle) -> Result<Option<updater::UpdateInfo>, String> {
    updater::check(&app).await
}

/// Unduh, pasang, lalu restart. Ditolak bila ada transaksi terbuka atau proses transfer berjalan.
#[cfg(any(target_os = "macos", windows))]
#[tauri::command]
async fn update_install(app: tauri::AppHandle) -> Result<(), String> {
    updater::install(&app).await
}

#[cfg(not(any(target_os = "macos", windows)))]
#[tauri::command]
async fn update_check() -> Result<Option<JsonValue>, String> {
    Err("Pembaruan otomatis hanya untuk macOS & Windows.".into())
}

#[cfg(not(any(target_os = "macos", windows)))]
#[tauri::command]
async fn update_install() -> Result<(), String> {
    Err("Pembaruan otomatis hanya untuk macOS & Windows.".into())
}

pub fn run() {
    let builder = tauri::Builder::default().plugin(tauri_plugin_dialog::init());
    #[cfg(any(target_os = "macos", windows))]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    builder
        .invoke_handler(tauri::generate_handler![call, cancel_job, query_cancel, update_check, update_install])
        .build(tauri::generate_context!())
        .expect("gagal membangun TautDB")
        .run(|_, event| {
            if let tauri::RunEvent::Exit = event {
                ssh::close_all();
            }
        });
}
