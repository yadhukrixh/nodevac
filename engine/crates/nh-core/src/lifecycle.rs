use crate::config::{log_error, log_info, log_warn, now_unix};
use crate::db::Database;
use crate::discovery::validate_safe_project_path;
use crate::models::{AppConfig, LifecycleState, LockfileType, PackageManager, Project};
use crate::pkg_manager::{inspect_project_manifest, run_reproducible_install};
use crate::process::detect_active_processes_for_projects;
use crate::storage::{is_project_volume_available, measure_node_modules, stat_volume};
use crate::{NhError, Result};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, TryLockError};

pub struct OperationLocks {
    locks: Mutex<HashMap<i64, Arc<Mutex<()>>>>,
}

impl Default for OperationLocks {
    fn default() -> Self {
        Self::new()
    }
}

impl OperationLocks {
    pub fn new() -> Self {
        Self {
            locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn get_lock(&self, project_id: i64) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        map.entry(project_id)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
}

pub fn recover_incomplete_operations(db: &Database) -> Result<usize> {
    let projects = db.list_projects()?;
    let mut recovered = 0usize;
    for mut p in projects {
        if p.state != LifecycleState::Hibernating && p.state != LifecycleState::Restoring {
            continue;
        }
        let prev = p.state;
        if !is_project_volume_available(&p) {
            p.state = LifecycleState::Unavailable;
            p.last_error = Some("Volume unavailable during startup recovery.".into());
        } else {
            let pdir = Path::new(&p.canonical_path);
            let stats = measure_node_modules(pdir).unwrap_or_default();
            p.node_modules_exists = stats.node_modules_exists;
            p.logical_bytes = stats.logical_bytes;
            p.allocated_bytes = stats.allocated_bytes;
            p.reclaimable_bytes = stats.reclaimable_bytes;
            p.package_count = stats.package_count;

            if prev == LifecycleState::Hibernating && !stats.node_modules_exists {
                p.state = LifecycleState::Hibernated;
                p.last_error = None;
            } else if prev == LifecycleState::Hibernating {
                p.state = LifecycleState::Error;
                p.last_error = Some(
                    "Hibernation was interrupted before completion; retry hibernate or wake.".into(),
                );
            } else {
                p.state = LifecycleState::Error;
                p.last_error = Some(
                    "Dependency restoration was interrupted before completion; run wake to retry."
                        .into(),
                );
            }
        }
        db.update_project(&p)?;
        let _ = db.add_log(
            Some(p.id),
            &p.name,
            "recovery",
            "ok",
            0,
            &format!("Recovered from {prev} to {}", p.state),
        );
        log_warn(&format!(
            "Recovered project '{}' from {prev} -> {}",
            p.name, p.state
        ));
        recovered += 1;
    }
    Ok(recovered)
}

pub fn refresh_project_status(db: &Database, project_id: i64) -> Result<Project> {
    let mut p = db
        .get_project_by_id(project_id)?
        .ok_or_else(|| NhError::NotFound(format!("project {project_id} not found")))?;

    if !is_project_volume_available(&p) {
        p.state = LifecycleState::Unavailable;
        db.update_project(&p)?;
        return Ok(p);
    }

    let pdir = Path::new(&p.canonical_path);
    if let Ok(manifest) = inspect_project_manifest(pdir) {
        p.package_manager = manifest.package_manager;
        p.lockfile_type = manifest.lockfile_type;
        p.name = manifest.name;
        if let Some(conflict) = manifest.conflict_detail {
            p.last_error = Some(conflict);
            p.state = LifecycleState::Error;
        } else if p.state == LifecycleState::Error
            && p.package_manager != PackageManager::Ambiguous
            && p.package_manager != PackageManager::Unknown
        {
            p.last_error = None;
            p.state = if pdir.join("node_modules").exists() {
                LifecycleState::Idle
            } else {
                LifecycleState::Hibernated
            };
        }
    }

    let stats = measure_node_modules(pdir)?;
    p.node_modules_exists = stats.node_modules_exists;
    p.logical_bytes = stats.logical_bytes;
    p.allocated_bytes = stats.allocated_bytes;
    p.reclaimable_bytes = stats.reclaimable_bytes;
    p.package_count = stats.package_count;
    p.has_symlinks = stats.has_symlinks;
    p.has_hardlinks = stats.has_hardlinks;

    if p.state == LifecycleState::Unavailable {
        p.state = if p.node_modules_exists {
            LifecycleState::Idle
        } else {
            LifecycleState::Hibernated
        };
    }

    let procs = detect_active_processes_for_projects(std::slice::from_ref(&p));
    if let Some(active) = procs.get(&p.id) {
        p.active_processes = active.clone();
        if p.node_modules_exists
            && p.state != LifecycleState::Hibernating
            && p.state != LifecycleState::Restoring
        {
            p.state = LifecycleState::Active;
            p.last_activity_at = now_unix();
        }
    } else if p.state == LifecycleState::Active {
        p.state = if p.node_modules_exists {
            LifecycleState::Idle
        } else {
            LifecycleState::Hibernated
        };
    } else if p.state == LifecycleState::Idle && !p.node_modules_exists {
        p.state = LifecycleState::Hibernated;
    } else if p.state == LifecycleState::Hibernated && p.node_modules_exists {
        p.state = LifecycleState::Idle;
    }

    db.update_project(&p)?;
    Ok(p)
}

pub fn hibernate_project(
    db: &Database,
    locks: &OperationLocks,
    project_id: i64,
    is_auto: bool,
) -> Result<Project> {
    // 1. Acquire project-specific operation lock
    let lock = locks.get_lock(project_id);
    let _guard = match lock.try_lock() {
        Ok(g) => g,
        Err(TryLockError::WouldBlock) => {
            return Err(NhError::OperationInProgress(format!(
                "another operation is already running on project {project_id}"
            )));
        }
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
    };

    // 2. Verify project still exists and volume is available
    let mut p = db
        .get_project_by_id(project_id)?
        .ok_or_else(|| NhError::NotFound(format!("project {project_id} not found")))?;

    if !is_project_volume_available(&p) {
        p.state = LifecycleState::Unavailable;
        db.update_project(&p)?;
        return Err(NhError::VolumeUnavailable(format!(
            "volume for '{}' ({}) is not connected",
            p.name, p.mount_point
        )));
    }

    // 3. Recheck lifecycle state and auto-hibernation safety rules
    match p.state {
        LifecycleState::Hibernating | LifecycleState::Restoring => {
            return Err(NhError::OperationInProgress(format!(
                "project '{}' is currently {}",
                p.name, p.state
            )));
        }
        LifecycleState::Hibernated if !Path::new(&p.canonical_path).join("node_modules").exists() => {
            return Ok(p);
        }
        _ => {}
    }

    if is_auto {
        if p.excluded_auto || p.is_monorepo {
            return Err(NhError::SafetyViolation(format!(
                "project '{}' is excluded from automatic hibernation",
                p.name
            )));
        }
        if let Some(until) = p.protected_until {
            if now_unix() < until {
                return Err(NhError::SafetyViolation(format!(
                    "project '{}' is temporarily protected from hibernation",
                    p.name
                )));
            }
        }
        if p.package_manager == PackageManager::Ambiguous
            || p.lockfile_type == LockfileType::Multiple
        {
            return Err(NhError::SafetyViolation(format!(
                "project '{}' has ambiguous package manager configuration",
                p.name
            )));
        }
    }

    // 4. Verify no protected processes are using dependencies
    let active_map = detect_active_processes_for_projects(std::slice::from_ref(&p));
    if let Some(procs) = active_map.get(&p.id) {
        p.state = LifecycleState::Active;
        p.last_activity_at = now_unix();
        p.active_processes = procs.clone();
        db.update_project(&p)?;
        return Err(NhError::SafetyViolation(format!(
            "refusing to hibernate '{}': active process detected ({})",
            p.name,
            procs.join(", ")
        )));
    }

    // 5-6. Identify exact node_modules path & verify project ownership
    let proj_canon = fs::canonicalize(&p.canonical_path)?;
    validate_safe_project_path(&proj_canon)?;
    if proj_canon.to_string_lossy() != p.canonical_path {
        return Err(NhError::SafetyViolation(
            "project canonical path changed unexpectedly".into(),
        ));
    }
    let nm_path = proj_canon.join("node_modules");
    if nm_path.parent() != Some(proj_canon.as_path()) {
        return Err(NhError::SafetyViolation(
            "node_modules parent verification failed".into(),
        ));
    }

    // 7-8. Detect symlink vs real directory; refuse unsafe configurations
    let meta = match fs::symlink_metadata(&nm_path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            p.state = LifecycleState::Hibernated;
            p.node_modules_exists = false;
            p.logical_bytes = 0;
            p.allocated_bytes = 0;
            p.reclaimable_bytes = 0;
            p.package_count = 0;
            db.update_project(&p)?;
            return Ok(p);
        }
        Err(e) => return Err(e.into()),
    };

    if meta.file_type().is_symlink() {
        return Err(NhError::SafetyViolation(format!(
            "refusing to hibernate '{}': node_modules is a symbolic link",
            p.name
        )));
    }
    if !meta.is_dir() {
        return Err(NhError::SafetyViolation(format!(
            "refusing to hibernate '{}': node_modules is not a directory",
            p.name
        )));
    }

    let prev_stats = measure_node_modules(&proj_canon)?;
    p.state = LifecycleState::Hibernating;
    p.last_error = None;
    db.update_project(&p)?;

    // 9. Final active-process check right before removal
    let active_recheck = detect_active_processes_for_projects(std::slice::from_ref(&p));
    if let Some(procs) = active_recheck.get(&p.id) {
        p.state = LifecycleState::Active;
        p.last_activity_at = now_unix();
        p.active_processes = procs.clone();
        db.update_project(&p)?;
        return Err(NhError::SafetyViolation(format!(
            "hibernation cancelled: process became active ({})",
            procs.join(", ")
        )));
    }

    // 10. Safely remove node_modules (std::fs::remove_dir_all does not follow symlinks)
    if let Err(e) = fs::remove_dir_all(&nm_path) {
        p.state = LifecycleState::Error;
        p.last_error = Some(format!("Failed to remove node_modules: {e}"));
        let _ = db.update_project(&p);
        let _ = db.add_log(
            Some(p.id),
            &p.name,
            "hibernate",
            "error",
            0,
            &format!("Failed to remove node_modules: {e}"),
        );
        log_error(&format!("Failed to hibernate '{}': {e}", p.name));
        return Err(NhError::Io(e));
    }

    // 11. Verify successful removal
    if fs::symlink_metadata(&nm_path).is_ok() {
        p.state = LifecycleState::Error;
        p.last_error = Some("node_modules still present after removal attempt".into());
        let _ = db.update_project(&p);
        return Err(NhError::SafetyViolation(
            "node_modules still exists after deletion".into(),
        ));
    }

    // 12. Update database
    let now = now_unix();
    let reclaimed = prev_stats.reclaimable_bytes;
    p.state = LifecycleState::Hibernated;
    p.node_modules_exists = false;
    p.logical_bytes = 0;
    p.allocated_bytes = 0;
    p.reclaimable_bytes = 0;
    p.last_reclaimed_bytes = reclaimed;
    p.package_count = 0;
    p.has_symlinks = false;
    p.has_hardlinks = false;
    p.last_hibernated_at = Some(now);
    p.last_error = None;
    p.active_processes.clear();
    db.update_project(&p)?;

    let msg = format!(
        "{} hibernation complete (reclaimed {} bytes)",
        if is_auto { "Automatic" } else { "Manual" },
        reclaimed
    );
    let _ = db.add_log(
        Some(p.id),
        &p.name,
        "hibernate",
        "ok",
        reclaimed.min(i64::MAX as u64) as i64,
        &msg,
    );
    log_info(&format!("Hibernated '{}': {msg}", p.name));

    // 13-14. Lock released on drop; return updated project
    Ok(p)
}

pub fn wake_project(
    db: &Database,
    locks: &OperationLocks,
    project_id: i64,
    is_auto: bool,
    trust_on_manual: bool,
    cfg: &AppConfig,
) -> Result<Project> {
    let lock = locks.get_lock(project_id);
    let _guard = match lock.try_lock() {
        Ok(g) => g,
        Err(TryLockError::WouldBlock) => {
            return Err(NhError::OperationInProgress(format!(
                "another operation is already running on project {project_id}"
            )));
        }
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
    };

    let mut p = db
        .get_project_by_id(project_id)?
        .ok_or_else(|| NhError::NotFound(format!("project {project_id} not found")))?;

    if !is_project_volume_available(&p) {
        p.state = LifecycleState::Unavailable;
        db.update_project(&p)?;
        return Err(NhError::VolumeUnavailable(format!(
            "volume for '{}' ({}) is disconnected",
            p.name, p.mount_point
        )));
    }

    if p.state == LifecycleState::Hibernating || p.state == LifecycleState::Restoring {
        return Err(NhError::OperationInProgress(format!(
            "project '{}' is currently {}",
            p.name, p.state
        )));
    }

    if is_auto && !p.is_trusted {
        return Err(NhError::SafetyViolation(format!(
            "project '{}' is not trusted for automatic restoration; run `node-hibernate wake \"{}\"` or trust it first",
            p.name, p.name
        )));
    }

    if !is_auto && trust_on_manual && !p.is_trusted {
        p.is_trusted = true;
    }

    let proj_canon = fs::canonicalize(&p.canonical_path)?;
    // Re-inspect manifest to ensure current package manager & lockfile are valid
    let manifest = inspect_project_manifest(&proj_canon)?;
    p.package_manager = manifest.package_manager;
    p.lockfile_type = manifest.lockfile_type;

    if p.package_manager == PackageManager::Ambiguous
        || p.package_manager == PackageManager::Unknown
    {
        let reason = if p.package_manager == PackageManager::Ambiguous {
            manifest.conflict_detail.unwrap_or_else(|| {
                "Conflicting lockfiles or packageManager field detected; resolve before restoring."
                    .to_string()
            })
        } else {
            "No supported lockfile found; cannot perform reproducible installation.".to_string()
        };
        p.state = LifecycleState::Error;
        p.last_error = Some(reason.clone());
        db.update_project(&p)?;
        let _ = db.add_log(Some(p.id), &p.name, "wake", "error", 0, &reason);
        return Err(NhError::Unsupported(reason));
    }

    let nm_path = proj_canon.join("node_modules");
    if nm_path.exists() && p.state != LifecycleState::Error {
        let stats = measure_node_modules(&proj_canon)?;
        p.node_modules_exists = stats.node_modules_exists;
        p.logical_bytes = stats.logical_bytes;
        p.allocated_bytes = stats.allocated_bytes;
        p.reclaimable_bytes = stats.reclaimable_bytes;
        p.package_count = stats.package_count;
        p.state = LifecycleState::Idle;
        p.last_activity_at = now_unix();
        db.update_project(&p)?;
        return Ok(p);
    }

    p.state = LifecycleState::Restoring;
    p.last_error = None;
    db.update_project(&p)?;

    match run_reproducible_install(&proj_canon, p.package_manager, cfg.install_timeout_secs) {
        Ok(install_msg) => {
            let stats = measure_node_modules(&proj_canon)?;
            if !stats.node_modules_exists {
                p.state = LifecycleState::Error;
                p.last_error = Some(
                    "Package manager finished but node_modules directory was not created.".into(),
                );
                db.update_project(&p)?;
                return Err(NhError::PackageManager(
                    "node_modules missing after install".into(),
                ));
            }
            let now = now_unix();
            p.state = LifecycleState::Idle;
            p.node_modules_exists = true;
            p.logical_bytes = stats.logical_bytes;
            p.allocated_bytes = stats.allocated_bytes;
            p.reclaimable_bytes = stats.reclaimable_bytes;
            p.package_count = stats.package_count;
            p.has_symlinks = stats.has_symlinks;
            p.has_hardlinks = stats.has_hardlinks;
            p.last_restored_at = Some(now);
            p.last_activity_at = now;
            p.last_error = None;
            db.update_project(&p)?;

            let _ = db.add_log(
                Some(p.id),
                &p.name,
                "wake",
                "ok",
                -(stats.allocated_bytes.min(i64::MAX as u64) as i64),
                &install_msg,
            );
            log_info(&format!("Restored '{}': {install_msg}", p.name));
            Ok(p)
        }
        Err(err) => {
            let err_msg = err.to_string();
            p.state = LifecycleState::Error;
            p.last_error = Some(err_msg.clone());
            // Do not mark restored! Measure whatever partial state may exist
            if let Ok(stats) = measure_node_modules(&proj_canon) {
                p.node_modules_exists = stats.node_modules_exists;
                p.logical_bytes = stats.logical_bytes;
                p.allocated_bytes = stats.allocated_bytes;
                p.reclaimable_bytes = stats.reclaimable_bytes;
                p.package_count = stats.package_count;
            }
            let _ = db.update_project(&p);
            let _ = db.add_log(Some(p.id), &p.name, "wake", "error", 0, &err_msg);
            log_error(&format!("Failed to restore '{}': {err_msg}", p.name));
            Err(err)
        }
    }
}

pub fn evaluate_projects_tick(
    db: &Database,
    locks: &OperationLocks,
    fs_activity: &HashMap<i64, i64>,
    cfg: &AppConfig,
) -> Result<Vec<(String, String)>> {
    let mut events = Vec::new();
    let projects = db.list_projects()?;
    let now = now_unix();

    // Check volume availability first
    let mut available_projects = Vec::new();
    for mut p in projects {
        let vol_ok = is_project_volume_available(&p);
        if !vol_ok {
            if p.state != LifecycleState::Unavailable {
                p.state = LifecycleState::Unavailable;
                db.update_project(&p)?;
                log_warn(&format!(
                    "Project '{}' volume '{}' disconnected; marked UNAVAILABLE",
                    p.name, p.mount_point
                ));
            }
            continue;
        }
        if p.state == LifecycleState::Unavailable {
            // Volume reconnected: refresh volume info & state
            if let Ok(v) = stat_volume(Path::new(&p.canonical_path)) {
                p.volume_id = v.volume_id;
                p.mount_point = v.mount_point;
            }
            let stats = measure_node_modules(Path::new(&p.canonical_path)).unwrap_or_default();
            p.node_modules_exists = stats.node_modules_exists;
            p.logical_bytes = stats.logical_bytes;
            p.allocated_bytes = stats.allocated_bytes;
            p.reclaimable_bytes = stats.reclaimable_bytes;
            p.package_count = stats.package_count;
            p.state = if p.node_modules_exists {
                LifecycleState::Idle
            } else {
                LifecycleState::Hibernated
            };
            p.last_activity_at = now;
            db.update_project(&p)?;
            log_info(&format!("Project '{}' volume reconnected", p.name));
        }
        available_projects.push(p);
    }

    let active_procs = detect_active_processes_for_projects(&available_projects);

    for mut p in available_projects {
        if p.state == LifecycleState::Hibernating || p.state == LifecycleState::Restoring {
            continue;
        }

        let procs = active_procs.get(&p.id).cloned().unwrap_or_default();
        let fs_ts = fs_activity.get(&p.id).copied().unwrap_or(0);
        if fs_ts > p.last_activity_at {
            p.last_activity_at = fs_ts;
        }

        if !procs.is_empty() {
            p.last_activity_at = now;
            p.active_processes = procs;
            if p.node_modules_exists && p.state != LifecycleState::Active {
                p.state = LifecycleState::Active;
            }
            db.update_project(&p)?;
            continue;
        }

        // No protected process running
        p.active_processes.clear();
        if p.state == LifecycleState::Active {
            p.state = if p.node_modules_exists {
                LifecycleState::Idle
            } else {
                LifecycleState::Hibernated
            };
            db.update_project(&p)?;
        } else if p.state == LifecycleState::Idle && !p.node_modules_exists {
            p.state = LifecycleState::Hibernated;
            db.update_project(&p)?;
        } else if p.state == LifecycleState::Hibernated && p.node_modules_exists {
            p.state = LifecycleState::Idle;
            p.last_activity_at = now;
            db.update_project(&p)?;
        } else if fs_ts > 0 {
            db.update_project(&p)?;
        }

        // Check automatic hibernation eligibility
        if !cfg.auto_hibernate_enabled || cfg.daemon_paused {
            continue;
        }
        if p.state != LifecycleState::Idle || !p.node_modules_exists {
            continue;
        }
        if p.excluded_auto || p.is_monorepo {
            continue;
        }
        if p.package_manager == PackageManager::Ambiguous
            || p.package_manager == PackageManager::Unknown
        {
            continue;
        }
        if let Some(until) = p.protected_until {
            if now < until {
                continue;
            }
        }

        let threshold = p
            .inactivity_threshold_secs
            .unwrap_or(cfg.default_inactivity_secs)
            .max(5);
        if now.saturating_sub(p.last_activity_at) >= threshold {
            match hibernate_project(db, locks, p.id, true) {
                Ok(hib) => {
                    events.push((
                        "hibernated".into(),
                        format!(
                            "Auto-hibernated '{}' (reclaimed {} bytes)",
                            hib.name, hib.last_reclaimed_bytes
                        ),
                    ));
                }
                Err(e) => {
                    log_warn(&format!("Skipped auto-hibernation for '{}': {e}", p.name));
                }
            }
        }
    }

    Ok(events)
}
