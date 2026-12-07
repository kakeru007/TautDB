//! Batch Pipeline: merangkai banyak pemetaan tersimpan Transfer Kustom agar dapat
//! divalidasi sekaligus dan dijalankan berurutan dalam satu perintah.

use crate::{store, transfer};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Instant;

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PipelineStep {
    pub mapping_id: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Pipeline {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "yes")]
    pub stop_on_error: bool,
    #[serde(default)]
    pub steps: Vec<PipelineStep>,
    #[serde(default)]
    pub updated: String,
}

fn pipelines_file() -> PathBuf {
    store::app_dir().join("pipelines.json")
}

pub fn list() -> Vec<Pipeline> {
    let mut v: Vec<Pipeline> = fs::read_to_string(pipelines_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

pub fn save(mut p: Pipeline) -> Result<Pipeline, String> {
    p.name = p.name.trim().to_string();
    if p.name.is_empty() {
        return Err("Nama pipeline wajib diisi.".into());
    }
    if p.name.chars().count() > 120 {
        return Err("Nama pipeline maksimal 120 karakter.".into());
    }
    p.description = p.description.trim().to_string();
    p.steps.retain(|s| !s.mapping_id.trim().is_empty());
    if p.steps.is_empty() {
        return Err("Tambahkan minimal satu pemetaan ke pipeline.".into());
    }
    let mut all = list();
    if p.id.is_empty() {
        p.id = store::new_id("pipe");
    }
    if all.iter().any(|x| x.id != p.id && x.name.eq_ignore_ascii_case(&p.name)) {
        return Err(format!("Sudah ada pipeline bernama '{}'.", p.name));
    }
    p.updated = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    match all.iter_mut().find(|x| x.id == p.id) {
        Some(slot) => *slot = p.clone(),
        None => all.push(p.clone()),
    }
    let json = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    store::write_private(&pipelines_file(), &json)?;
    Ok(p)
}

pub fn delete(id: &str) -> Result<(), String> {
    let mut all = list();
    if !all.iter().any(|x| x.id == id) {
        return Err("Pipeline tidak ditemukan (mungkin sudah dihapus).".into());
    }
    all.retain(|x| x.id != id);
    let json = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    store::write_private(&pipelines_file(), &json)
}

/// Konversi `SavedMapping` menjadi `TransferSpec` lengkap dengan flag konfirmasi eksplisit.
pub fn saved_to_spec(m: &transfer::SavedMapping, confirm_overwrite: bool, confirm_skip: bool) -> transfer::TransferSpec {
    transfer::TransferSpec {
        src_conn: m.src_conn.clone(),
        src_db: m.src_db.clone(),
        src_table: m.src_table.clone(),
        joins: m.joins.clone(),
        tgt_conn: m.tgt_conn.clone(),
        tgt_db: m.tgt_db.clone(),
        tgt_table: m.tgt_table.clone(),
        where_clause: m.where_clause.clone(),
        write_mode: if m.write_mode.trim().is_empty() { "INSERT".into() } else { m.write_mode.clone() },
        truncate_first: m.truncate_first,
        confirm_overwrite: confirm_overwrite && m.truncate_first,
        atomic: m.atomic,
        batch_size: if m.batch_size == 0 { 1000 } else { m.batch_size },
        limit: m.limit,
        mappings: m.mappings.clone(),
        confirm_skip,
    }
}

// --------------------------------------------------------------------------
// Preflight massal
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelinePreflightReq {
    pub steps: Vec<PipelineStep>,
    #[serde(default = "yes")]
    pub deep: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PipelineStepPreflight {
    pub index: usize,
    pub mapping_id: String,
    pub mapping_name: String,
    pub enabled: bool,
    pub source: String,
    pub target: String,
    pub write_mode: String,
    pub truncate_first: bool,
    /// "siap" | "peringatan" | "error" | "hilang" | "nonaktif" | "dibatalkan"
    pub status: String,
    pub can_run: bool,
    pub source_rows: Option<u64>,
    pub target_rows: u64,
    pub rows_excluded: u64,
    pub errors: usize,
    pub warnings: usize,
    pub message: String,
    pub issues: Vec<transfer::Issue>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct PipelinePreflightReport {
    pub can_run: bool,
    pub active_steps: usize,
    pub ready_steps: usize,
    pub failed_steps: usize,
    pub disabled_steps: usize,
    pub total_source_rows: u64,
    pub total_excluded: u64,
    pub has_truncate: bool,
    pub cancelled: bool,
    pub steps: Vec<PipelineStepPreflight>,
}

pub fn preflight(req: &PipelinePreflightReq, progress: &dyn Fn(transfer::Progress)) -> Result<PipelinePreflightReport, String> {
    transfer::CANCEL.store(false, Ordering::SeqCst);
    let saved_map: HashMap<String, transfer::SavedMapping> = transfer::saved_list().into_iter().map(|m| (m.id.clone(), m)).collect();
    let active_total = req.steps.iter().filter(|s| s.enabled).count();
    let mut rep = PipelinePreflightReport { active_steps: active_total, ..Default::default() };
    let mut active_idx = 0usize;

    for (idx, step) in req.steps.iter().enumerate() {
        let m_opt = saved_map.get(&step.mapping_id);
        let mapping_name = m_opt.map(|m| m.name.clone()).unwrap_or_else(|| step.mapping_id.clone());
        let source = m_opt.map(|m| format!("{}.{}", m.src_db, m.src_table)).unwrap_or_default();
        let target = m_opt.map(|m| format!("{}.{}", m.tgt_db, m.tgt_table)).unwrap_or_default();
        let write_mode =
            m_opt.map(|m| if m.write_mode.trim().is_empty() { "INSERT".into() } else { m.write_mode.clone() }).unwrap_or_default();
        let truncate_first = m_opt.map(|m| m.truncate_first).unwrap_or(false);

        if !step.enabled {
            rep.disabled_steps += 1;
            rep.steps.push(PipelineStepPreflight {
                index: idx + 1,
                mapping_id: step.mapping_id.clone(),
                mapping_name,
                enabled: false,
                source,
                target,
                write_mode,
                truncate_first,
                status: "nonaktif".into(),
                can_run: true,
                source_rows: None,
                target_rows: 0,
                rows_excluded: 0,
                errors: 0,
                warnings: 0,
                message: "Langkah dinonaktifkan (tidak dijalankan).".into(),
                issues: Vec::new(),
            });
            continue;
        }

        if transfer::CANCEL.load(Ordering::SeqCst) {
            rep.cancelled = true;
            rep.failed_steps += 1;
            rep.steps.push(PipelineStepPreflight {
                index: idx + 1,
                mapping_id: step.mapping_id.clone(),
                mapping_name,
                enabled: true,
                source,
                target,
                write_mode,
                truncate_first,
                status: "dibatalkan".into(),
                can_run: false,
                source_rows: None,
                target_rows: 0,
                rows_excluded: 0,
                errors: 1,
                warnings: 0,
                message: "Validasi dibatalkan oleh pengguna.".into(),
                issues: Vec::new(),
            });
            continue;
        }

        let Some(m) = m_opt else {
            rep.failed_steps += 1;
            rep.steps.push(PipelineStepPreflight {
                index: idx + 1,
                mapping_id: step.mapping_id.clone(),
                mapping_name,
                enabled: true,
                source,
                target,
                write_mode,
                truncate_first,
                status: "hilang".into(),
                can_run: false,
                source_rows: None,
                target_rows: 0,
                rows_excluded: 0,
                errors: 1,
                warnings: 0,
                message: "Pemetaan tersimpan tidak ditemukan (mungkin sudah dihapus).".into(),
                issues: Vec::new(),
            });
            continue;
        };

        active_idx += 1;
        progress(transfer::Progress {
            job: "pipeline_preflight".into(),
            stage: "preflight".into(),
            done: active_idx as u64,
            total: active_total as u64,
            message: format!("Validasi {active_idx}/{active_total}: {}…", m.name),
        });

        let spec = saved_to_spec(m, m.truncate_first, false);
        match transfer::preflight(&spec, req.deep) {
            Ok(pf) => {
                let errors = pf.issues.iter().filter(|i| i.level == "error").count();
                let warnings = pf.issues.iter().filter(|i| i.level == "warn").count();
                let status = if !pf.can_run {
                    "error"
                } else if warnings > 0 {
                    "peringatan"
                } else {
                    "siap"
                };
                if pf.can_run {
                    rep.ready_steps += 1;
                } else {
                    rep.failed_steps += 1;
                }
                rep.total_source_rows += pf.source_rows.unwrap_or(0);
                rep.total_excluded += pf.rows_excluded;
                rep.has_truncate |= m.truncate_first;
                let message = if !pf.can_run {
                    pf.issues
                        .iter()
                        .find(|i| i.level == "error")
                        .map(|i| i.message.clone())
                        .unwrap_or_else(|| format!("{errors} error validasi"))
                } else if warnings > 0 {
                    format!("{} baris siap · {warnings} peringatan", pf.source_rows.unwrap_or(0))
                } else if let Some(n) = pf.source_rows {
                    format!("{n} baris siap ditransfer")
                } else {
                    "Pratinjau siap".into()
                };
                rep.steps.push(PipelineStepPreflight {
                    index: idx + 1,
                    mapping_id: m.id.clone(),
                    mapping_name: m.name.clone(),
                    enabled: true,
                    source,
                    target,
                    write_mode,
                    truncate_first,
                    status: status.into(),
                    can_run: pf.can_run,
                    source_rows: pf.source_rows,
                    target_rows: pf.target_rows,
                    rows_excluded: pf.rows_excluded,
                    errors,
                    warnings,
                    message,
                    issues: pf.issues,
                });
            }
            Err(e) => {
                rep.failed_steps += 1;
                rep.steps.push(PipelineStepPreflight {
                    index: idx + 1,
                    mapping_id: m.id.clone(),
                    mapping_name: m.name.clone(),
                    enabled: true,
                    source,
                    target,
                    write_mode,
                    truncate_first,
                    status: "error".into(),
                    can_run: false,
                    source_rows: None,
                    target_rows: 0,
                    rows_excluded: 0,
                    errors: 1,
                    warnings: 0,
                    message: e,
                    issues: Vec::new(),
                });
            }
        }
    }

    rep.can_run = rep.active_steps > 0 && rep.failed_steps == 0 && !rep.cancelled;
    Ok(rep)
}

// --------------------------------------------------------------------------
// Eksekusi berurutan
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineRunSpec {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "yes")]
    pub stop_on_error: bool,
    pub steps: Vec<PipelineStep>,
    #[serde(default)]
    pub confirm_overwrite: bool,
    #[serde(default)]
    pub confirm_skip: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineStepResult {
    pub index: usize,
    pub mapping_id: String,
    pub mapping_name: String,
    pub enabled: bool,
    pub source: String,
    pub target: String,
    pub write_mode: String,
    pub verdict: String,
    pub ok: bool,
    pub rows_source: u64,
    pub rows_written: u64,
    pub rows_skipped: u64,
    pub rows_excluded: u64,
    pub duration_ms: u128,
    pub rolled_back: bool,
    pub message: String,
    pub report_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PipelineReport {
    pub id: String,
    pub kind: String,
    pub pipeline_name: String,
    pub started: String,
    pub finished: String,
    pub duration_ms: u128,
    pub stop_on_error: bool,
    pub ok: bool,
    pub verdict: String,
    pub summary: String,
    pub total_steps: usize,
    pub active_steps: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub skipped: usize,
    pub total_rows_source: u64,
    pub total_rows_written: u64,
    pub total_rows_skipped: u64,
    pub steps: Vec<PipelineStepResult>,
    pub report_path: Option<String>,
}

pub fn run(spec: &PipelineRunSpec, job: &str, progress: &dyn Fn(transfer::Progress)) -> Result<PipelineReport, String> {
    let saved_map: HashMap<String, transfer::SavedMapping> = transfer::saved_list().into_iter().map(|m| (m.id.clone(), m)).collect();
    let active_total = spec.steps.iter().filter(|s| s.enabled).count();
    if active_total == 0 {
        return Err("Pipeline tidak memiliki langkah aktif.".into());
    }
    let has_truncate = spec.steps.iter().filter(|s| s.enabled).any(|s| saved_map.get(&s.mapping_id).is_some_and(|m| m.truncate_first));
    if has_truncate && !spec.confirm_overwrite {
        return Err("Pipeline memuat langkah yang mengosongkan tabel tujuan — butuh konfirmasi eksplisit.".into());
    }
    for s in spec.steps.iter().filter(|s| s.enabled) {
        if let Some(m) = saved_map.get(&s.mapping_id) {
            store::require_writable(&m.tgt_conn, &format!("menjalankan langkah pipeline '{}'", m.name))?;
        }
    }

    let now = chrono::Local::now();
    let slug: String = spec.name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(32).collect();
    let suffix = if slug.is_empty() { "pipeline" } else { slug.as_str() };
    let mut rep = PipelineReport {
        id: format!("{}_{}", now.format("%Y%m%d_%H%M%S"), suffix),
        kind: "pipeline".into(),
        pipeline_name: if spec.name.trim().is_empty() { "Batch Pipeline".into() } else { spec.name.trim().to_string() },
        started: now.format("%Y-%m-%d %H:%M:%S").to_string(),
        stop_on_error: spec.stop_on_error,
        total_steps: spec.steps.len(),
        active_steps: active_total,
        ..Default::default()
    };

    let t0 = Instant::now();
    let mut halted = false;
    let mut cancelled = false;
    let mut cur_active = 0usize;

    for (idx, step) in spec.steps.iter().enumerate() {
        let m_opt = saved_map.get(&step.mapping_id);
        let mapping_name = m_opt.map(|m| m.name.clone()).unwrap_or_else(|| step.mapping_id.clone());
        let source = m_opt.map(|m| format!("{}.{}", m.src_db, m.src_table)).unwrap_or_default();
        let target = m_opt.map(|m| format!("{}.{}", m.tgt_db, m.tgt_table)).unwrap_or_default();
        let write_mode =
            m_opt.map(|m| if m.write_mode.trim().is_empty() { "INSERT".into() } else { m.write_mode.clone() }).unwrap_or_default();

        if !step.enabled {
            rep.steps.push(PipelineStepResult {
                index: idx + 1,
                mapping_id: step.mapping_id.clone(),
                mapping_name,
                enabled: false,
                source,
                target,
                write_mode,
                verdict: "NONAKTIF".into(),
                ok: true,
                rows_source: 0,
                rows_written: 0,
                rows_skipped: 0,
                rows_excluded: 0,
                duration_ms: 0,
                rolled_back: false,
                message: "Langkah dinonaktifkan.".into(),
                report_path: None,
            });
            continue;
        }

        if cancelled || transfer::CANCEL.load(Ordering::SeqCst) {
            cancelled = true;
            rep.skipped += 1;
            rep.steps.push(PipelineStepResult {
                index: idx + 1,
                mapping_id: step.mapping_id.clone(),
                mapping_name,
                enabled: true,
                source,
                target,
                write_mode,
                verdict: "DIBATALKAN".into(),
                ok: false,
                rows_source: 0,
                rows_written: 0,
                rows_skipped: 0,
                rows_excluded: 0,
                duration_ms: 0,
                rolled_back: false,
                message: "Dibatalkan oleh pengguna.".into(),
                report_path: None,
            });
            continue;
        }

        if halted {
            rep.skipped += 1;
            rep.steps.push(PipelineStepResult {
                index: idx + 1,
                mapping_id: step.mapping_id.clone(),
                mapping_name,
                enabled: true,
                source,
                target,
                write_mode,
                verdict: "DILEWATI".into(),
                ok: false,
                rows_source: 0,
                rows_written: 0,
                rows_skipped: 0,
                rows_excluded: 0,
                duration_ms: 0,
                rolled_back: false,
                message: "Dihentikan karena langkah sebelumnya gagal.".into(),
                report_path: None,
            });
            continue;
        }

        let Some(m) = m_opt else {
            rep.failed += 1;
            if spec.stop_on_error {
                halted = true;
            }
            rep.steps.push(PipelineStepResult {
                index: idx + 1,
                mapping_id: step.mapping_id.clone(),
                mapping_name,
                enabled: true,
                source,
                target,
                write_mode,
                verdict: "GAGAL".into(),
                ok: false,
                rows_source: 0,
                rows_written: 0,
                rows_skipped: 0,
                rows_excluded: 0,
                duration_ms: 0,
                rolled_back: false,
                message: "Pemetaan tersimpan tidak ditemukan.".into(),
                report_path: None,
            });
            continue;
        };

        cur_active += 1;
        let step_prefix = format!("[{cur_active}/{active_total} · {}]", m.name);
        let step_emit = |p: transfer::Progress| {
            progress(transfer::Progress {
                job: job.into(),
                stage: p.stage,
                done: p.done,
                total: p.total,
                message: format!("{step_prefix} {}", p.message),
            });
        };

        let tspec = saved_to_spec(m, spec.confirm_overwrite, spec.confirm_skip);
        let r = transfer::execute(&tspec, job, &step_emit);
        let step_ok = r.error.is_none() && matches!(r.verdict.as_str(), "TERVERIFIKASI" | "TERVERIFIKASI_KONVERSI" | "JUMLAH_SAJA");
        let message = r.error.clone().unwrap_or_else(|| r.verdict_detail.clone());

        if r.verdict == "DIBATALKAN" || transfer::CANCEL.load(Ordering::SeqCst) {
            cancelled = true;
        }
        if step_ok {
            rep.succeeded += 1;
        } else {
            rep.failed += 1;
            if spec.stop_on_error {
                halted = true;
            }
        }
        rep.total_rows_source += r.rows_source;
        rep.total_rows_written += r.rows_written;
        rep.total_rows_skipped += r.rows_skipped;

        rep.steps.push(PipelineStepResult {
            index: idx + 1,
            mapping_id: m.id.clone(),
            mapping_name: m.name.clone(),
            enabled: true,
            source: r.source,
            target: r.target,
            write_mode: r.write_mode,
            verdict: r.verdict,
            ok: step_ok,
            rows_source: r.rows_source,
            rows_written: r.rows_written,
            rows_skipped: r.rows_skipped,
            rows_excluded: r.rows_excluded,
            duration_ms: r.duration_ms,
            rolled_back: r.rolled_back,
            message,
            report_path: r.report_path,
        });
    }

    rep.duration_ms = t0.elapsed().as_millis();
    rep.finished = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    rep.verdict = if cancelled {
        "DIBATALKAN"
    } else if rep.failed == 0 && rep.skipped == 0 {
        "SELESAI"
    } else if rep.succeeded > 0 {
        "SEBAGIAN_GAGAL"
    } else {
        "GAGAL"
    }
    .into();
    rep.ok = !cancelled && rep.failed == 0 && rep.skipped == 0;
    rep.summary = format!(
        "{}/{} langkah berhasil, {} gagal, {} dilewati · {} baris ditulis.",
        rep.succeeded, rep.active_steps, rep.failed, rep.skipped, rep.total_rows_written
    );
    rep.report_path = store::save_report("pipeline", &rep.id, &rep);

    progress(transfer::Progress {
        job: job.into(),
        stage: "selesai".into(),
        done: active_total as u64,
        total: active_total as u64,
        message: rep.summary.clone(),
    });
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_crud_and_validation() {
        let _ = fs::remove_file(pipelines_file());
        assert!(save(Pipeline::default()).unwrap_err().contains("Nama pipeline wajib"));
        assert!(save(Pipeline { name: "Kosong".into(), ..Default::default() }).unwrap_err().contains("minimal satu pemetaan"));

        let p1 = save(Pipeline {
            name: "  Migrasi HRD  ".into(),
            description: "  Master + transaksi ".into(),
            stop_on_error: true,
            steps: vec![
                PipelineStep { mapping_id: "map_1".into(), enabled: true },
                PipelineStep { mapping_id: "   ".into(), enabled: true },
                PipelineStep { mapping_id: "map_2".into(), enabled: false },
            ],
            ..Default::default()
        })
        .unwrap();
        assert_eq!(p1.name, "Migrasi HRD");
        assert_eq!(p1.description, "Master + transaksi");
        assert_eq!(p1.steps.len(), 2, "step kosong dibuang");
        assert!(!p1.id.is_empty());

        let dup = save(Pipeline { name: "migrasi hrd".into(), steps: p1.steps.clone(), ..Default::default() });
        assert!(dup.unwrap_err().contains("Sudah ada pipeline"));

        let mut p1_upd = p1.clone();
        p1_upd.steps.reverse();
        let p1_saved = save(p1_upd).unwrap();
        assert_eq!(p1_saved.steps[0].mapping_id, "map_2");
        assert!(!p1_saved.steps[0].enabled);

        let all = list();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, p1.id);

        delete(&p1.id).unwrap();
        assert!(list().is_empty());
        assert!(delete(&p1.id).unwrap_err().contains("tidak ditemukan"));
        let _ = fs::remove_file(pipelines_file());
    }

    #[test]
    fn saved_to_spec_defaults_and_confirm_flags() {
        let mut m = transfer::SavedMapping {
            id: "m1".into(),
            name: "Test".into(),
            src_conn: "s".into(),
            src_db: "old".into(),
            src_table: "t1".into(),
            tgt_conn: "t".into(),
            tgt_db: "new".into(),
            tgt_table: "t2".into(),
            truncate_first: false,
            write_mode: String::new(),
            batch_size: 0,
            ..Default::default()
        };
        let sp = saved_to_spec(&m, true, false);
        assert_eq!(sp.write_mode, "INSERT");
        assert_eq!(sp.batch_size, 1000);
        assert!(!sp.confirm_overwrite, "confirm_overwrite hanya true jika truncate_first true");
        assert!(!sp.confirm_skip);

        m.truncate_first = true;
        m.write_mode = "UPSERT".into();
        m.batch_size = 500;
        let sp2 = saved_to_spec(&m, true, true);
        assert_eq!(sp2.write_mode, "UPSERT");
        assert_eq!(sp2.batch_size, 500);
        assert!(sp2.confirm_overwrite);
        assert!(sp2.confirm_skip);
    }

    #[test]
    fn preflight_reports_missing_and_disabled_steps() {
        let map_path = store::app_dir().join("mappings.json");
        let _ = fs::remove_file(&map_path);
        let req = PipelinePreflightReq {
            steps: vec![
                PipelineStep { mapping_id: "tidak_ada_1".into(), enabled: false },
                PipelineStep { mapping_id: "tidak_ada_2".into(), enabled: true },
            ],
            deep: false,
        };
        let rep = preflight(&req, &|_| {}).unwrap();
        assert!(!rep.can_run);
        assert_eq!(rep.disabled_steps, 1);
        assert_eq!(rep.active_steps, 1);
        assert_eq!(rep.failed_steps, 1);
        assert_eq!(rep.steps[0].status, "nonaktif");
        assert!(rep.steps[0].can_run);
        assert_eq!(rep.steps[1].status, "hilang");
        assert!(!rep.steps[1].can_run);
    }
}
