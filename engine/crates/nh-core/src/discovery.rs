use crate::config::now_unix;
use crate::db::Database;
use crate::models::{LifecycleState, LockfileType, PackageManager, Project, ScanReport};
use crate::pkg_manager::inspect_project_manifest;
use crate::storage::{measure_node_modules, stat_volume};
use crate::{NhError, Result};
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    ".hg",
    ".svn",
    ".next",
    ".nuxt",
    ".output",
    ".turbo",
    ".cache",
    "dist",
    "build",
    "out",
    "target",
    "Pods",
    "DerivedData",
];

#[derive(Debug, Clone)]
pub struct DiscoveredProject {
    pub path: PathBuf,
    pub canonical_path: PathBuf,
    pub is_monorepo: bool,
    pub monorepo_reason: Option<String>,
}

pub fn detect_monorepo_status(dir: &Path, has_workspaces: bool, ancestor_project: Option<&Path>) -> (bool, Option<String>) {
    if has_workspaces {
        return (true, Some("package.json defines workspaces".into()));
    }
    if dir.join("pnpm-workspace.yaml").is_file() {
        return (true, Some("pnpm-workspace.yaml detected".into()));
    }
    if dir.join("lerna.json").is_file() {
        return (true, Some("lerna.json monorepo detected".into()));
    }
    if dir.join("nx.json").is_file() {
        return (true, Some("nx.json workspace detected".into()));
    }
    if dir.join("turbo.json").is_file() {
        return (true, Some("turbo.json monorepo detected".into()));
    }
    if let Some(anc) = ancestor_project {
        return (
            true,
            Some(format!(
                "nested inside parent Node.js project ({})",
                anc.display()
            )),
        );
    }
    (false, None)
}

pub fn scan_directory(root: &Path) -> Result<Vec<DiscoveredProject>> {
    if !root.exists() || !root.is_dir() {
        return Err(NhError::InvalidInput(format!(
            "scan root does not exist or is not a directory: {}",
            root.display()
        )));
    }

    let mut found = Vec::new();
    let mut visited_dirs: HashSet<(u64, u64)> = HashSet::new();
    walk_dir(root, None, &mut visited_dirs, &mut found, 0)?;
    Ok(found)
}

fn walk_dir(
    dir: &Path,
    ancestor_project: Option<&Path>,
    visited: &mut HashSet<(u64, u64)>,
    out: &mut Vec<DiscoveredProject>,
    depth: usize,
) -> Result<()> {
    if depth > 8 {
        return Ok(());
    }
    let meta = match fs::metadata(dir) {
        Ok(m) => m,
        Err(_) => return Ok(()),
    };
    if !visited.insert((meta.dev(), meta.ino())) {
        return Ok(());
    }

    let has_pkg = dir.join("package.json").is_file();
    let mut next_ancestor = ancestor_project;

    if has_pkg {
        let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let has_ws = inspect_project_manifest(&canonical)
            .map(|d| d.has_workspaces)
            .unwrap_or(false);
        let (is_mono, reason) = detect_monorepo_status(&canonical, has_ws, ancestor_project);
        out.push(DiscoveredProject {
            path: dir.to_path_buf(),
            canonical_path: canonical,
            is_monorepo: is_mono,
            monorepo_reason: reason,
        });
        next_ancestor = Some(dir);
    }

    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Ok(()),
    };

    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') || SKIP_DIRS.contains(&name_str.as_ref()) {
            continue;
        }
        let p = entry.path();
        if let Ok(md) = fs::metadata(&p) {
            if md.is_dir() {
                subdirs.push(p);
            }
        }
    }
    subdirs.sort();

    for sub in subdirs {
        walk_dir(&sub, next_ancestor, visited, out, depth + 1)?;
    }
    Ok(())
}

pub fn register_single_project(
    db: &Database,
    project_dir: &Path,
    trusted: bool,
    force_ancestor_check: bool,
) -> Result<Project> {
    if !project_dir.exists() || !project_dir.is_dir() {
        return Err(NhError::InvalidInput(format!(
            "project directory does not exist: {}",
            project_dir.display()
        )));
    }
    if !project_dir.join("package.json").is_file() {
        return Err(NhError::InvalidInput(format!(
            "no package.json found in {}",
            project_dir.display()
        )));
    }

    let canonical = fs::canonicalize(project_dir)?;
    validate_safe_project_path(&canonical)?;

    let manifest = inspect_project_manifest(&canonical)?;
    let vol = stat_volume(&canonical)?;
    let storage = measure_node_modules(&canonical)?;

    let ancestor = if force_ancestor_check {
        find_ancestor_project(&canonical)
    } else {
        None
    };
    let (is_mono, mono_reason) =
        detect_monorepo_status(&canonical, manifest.has_workspaces, ancestor.as_deref());

    let existing = db.get_project_by_canonical_path(&canonical.to_string_lossy())?;

    let mut excluded_auto = existing.as_ref().map(|p| p.excluded_auto).unwrap_or(false);
    let mut last_error = None;
    if is_mono {
        excluded_auto = true;
    }
    if manifest.lockfile_type == LockfileType::Multiple
        || manifest.package_manager == PackageManager::Ambiguous
    {
        excluded_auto = true;
        last_error = Some(manifest.conflict_detail.clone().unwrap_or_else(|| {
            "Conflicting lockfiles or packageManager configuration detected; resolve manually."
                .to_string()
        }));
    }

    let state = if last_error.is_some() {
        LifecycleState::Error
    } else if storage.node_modules_is_symlink {
        excluded_auto = true;
        LifecycleState::Idle
    } else if storage.node_modules_exists {
        if let Some(ref ex) = existing {
            if ex.state == LifecycleState::Active {
                LifecycleState::Active
            } else {
                LifecycleState::Idle
            }
        } else {
            LifecycleState::Idle
        }
    } else {
        LifecycleState::Hibernated
    };

    let now = now_unix();
    let project = Project {
        id: existing.as_ref().map(|p| p.id).unwrap_or(0),
        name: manifest.name,
        path: project_dir.to_string_lossy().into_owned(),
        canonical_path: canonical.to_string_lossy().into_owned(),
        volume_id: vol.volume_id,
        mount_point: vol.mount_point,
        package_manager: manifest.package_manager,
        lockfile_type: manifest.lockfile_type,
        state,
        node_modules_exists: storage.node_modules_exists,
        logical_bytes: storage.logical_bytes,
        allocated_bytes: storage.allocated_bytes,
        reclaimable_bytes: storage.reclaimable_bytes,
        last_reclaimed_bytes: existing.as_ref().map(|p| p.last_reclaimed_bytes).unwrap_or(0),
        package_count: storage.package_count,
        has_symlinks: storage.has_symlinks,
        has_hardlinks: storage.has_hardlinks,
        last_activity_at: existing.as_ref().map(|p| p.last_activity_at).unwrap_or(now),
        last_hibernated_at: existing.as_ref().and_then(|p| p.last_hibernated_at),
        last_restored_at: existing.as_ref().and_then(|p| p.last_restored_at),
        inactivity_threshold_secs: existing
            .as_ref()
            .and_then(|p| p.inactivity_threshold_secs),
        excluded_auto,
        protected_until: existing.as_ref().and_then(|p| p.protected_until),
        is_monorepo: is_mono,
        monorepo_reason: mono_reason,
        is_trusted: existing.as_ref().map(|p| p.is_trusted || trusted).unwrap_or(trusted),
        last_error,
        active_processes: Vec::new(),
        created_at: existing.as_ref().map(|p| p.created_at).unwrap_or(now),
        updated_at: now,
    };

    let saved = db.upsert_project(&project)?;
    if existing.is_none() {
        let _ = db.add_log(
            Some(saved.id),
            &saved.name,
            "register",
            "ok",
            0,
            &format!("Registered {}", saved.canonical_path),
        );
    }
    Ok(saved)
}

pub fn scan_and_register_root(db: &Database, root: &Path, trusted: bool) -> Result<ScanReport> {
    let canonical_root = fs::canonicalize(root)?;
    db.add_watch_root(&canonical_root.to_string_lossy())?;

    let discovered_list = scan_directory(&canonical_root)?;
    let mut projects = Vec::new();
    let mut newly_discovered = 0usize;
    let mut updated = 0usize;
    let mut skipped_monorepo = 0usize;

    for item in discovered_list {
        let existed = db
            .get_project_by_canonical_path(&item.canonical_path.to_string_lossy())?
            .is_some();
        match register_single_project(db, &item.path, trusted, false) {
            Ok(mut p) => {
                if item.is_monorepo && !p.is_monorepo {
                    p.is_monorepo = true;
                    p.monorepo_reason = item.monorepo_reason.clone();
                    p.excluded_auto = true;
                    let _ = db.update_project(&p);
                }
                if p.is_monorepo {
                    skipped_monorepo += 1;
                }
                if existed {
                    updated += 1;
                } else {
                    newly_discovered += 1;
                }
                projects.push(p);
            }
            Err(_) => continue,
        }
    }

    Ok(ScanReport {
        scanned_root: canonical_root.to_string_lossy().into_owned(),
        discovered: newly_discovered,
        updated,
        skipped_monorepo,
        projects,
    })
}

fn find_ancestor_project(canonical_dir: &Path) -> Option<PathBuf> {
    let mut cur = canonical_dir.parent();
    while let Some(dir) = cur {
        if dir == Path::new("/") || dir == Path::new("/Users") || dir == Path::new("/Volumes") {
            break;
        }
        if dir.join("package.json").is_file() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

pub fn validate_safe_project_path(canonical_path: &Path) -> Result<()> {
    if !canonical_path.is_absolute() {
        return Err(NhError::SafetyViolation(
            "project path must be absolute".into(),
        ));
    }
    let s = canonical_path.to_string_lossy();
    let forbidden = ["/", "/Users", "/System", "/Applications", "/Library", "/Volumes", "/tmp", "/var", "/etc", "/usr"];
    if forbidden.contains(&s.as_ref()) {
        return Err(NhError::SafetyViolation(format!(
            "refusing unsafe system path as project root: {s}"
        )));
    }
    if let Ok(home) = std::env::var("HOME") {
        if s.as_ref() == home {
            return Err(NhError::SafetyViolation(
                "refusing user home directory as project root".into(),
            ));
        }
    }
    Ok(())
}
