use crate::config::home_dir;
use crate::models::{LockfileType, PackageManager};
use crate::{NhError, Result};
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct PackageDetection {
    pub name: String,
    pub package_manager: PackageManager,
    pub lockfile_type: LockfileType,
    pub has_workspaces: bool,
    pub package_manager_field: Option<String>,
    pub conflict_detail: Option<String>,
}

pub fn inspect_project_manifest(project_dir: &Path) -> Result<PackageDetection> {
    let pkg_json_path = project_dir.join("package.json");
    let raw = fs::read_to_string(&pkg_json_path)?;
    let parsed: Value = serde_json::from_str(&raw).map_err(|e| {
        NhError::InvalidInput(format!("invalid package.json in {}: {e}", project_dir.display()))
    })?;

    let dir_name = project_dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "unknown".to_string());

    let name = parsed
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .unwrap_or(dir_name);

    let has_workspaces = parsed.get("workspaces").is_some();
    let pm_field = parsed
        .get("packageManager")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string());

    let has_npm_lock = project_dir.join("package-lock.json").is_file()
        || project_dir.join("npm-shrinkwrap.json").is_file();
    let has_pnpm_lock = project_dir.join("pnpm-lock.yaml").is_file();
    let has_yarn_lock = project_dir.join("yarn.lock").is_file();

    let lockfile_count = [has_npm_lock, has_pnpm_lock, has_yarn_lock]
        .into_iter()
        .filter(|x| *x)
        .count();

    let lockfile_type = if lockfile_count > 1 {
        LockfileType::Multiple
    } else if has_npm_lock {
        LockfileType::PackageLock
    } else if has_pnpm_lock {
        LockfileType::PnpmLock
    } else if has_yarn_lock {
        LockfileType::YarnLock
    } else {
        LockfileType::None
    };

    // Priority 1: conflicting lockfiles must not guess
    if lockfile_type == LockfileType::Multiple {
        let mut found = Vec::new();
        if has_npm_lock { found.push("package-lock.json"); }
        if has_pnpm_lock { found.push("pnpm-lock.yaml"); }
        if has_yarn_lock { found.push("yarn.lock"); }
        return Ok(PackageDetection {
            name,
            package_manager: PackageManager::Ambiguous,
            lockfile_type,
            has_workspaces,
            package_manager_field: pm_field,
            conflict_detail: Some(format!(
                "Multiple lockfiles found ({}); remove unused lockfile(s).",
                found.join(", ")
            )),
        });
    }

    // Priority 2: explicit packageManager field in package.json
    if let Some(ref spec) = pm_field {
        let pm = parse_package_manager_field(spec, project_dir);
        if pm != PackageManager::Unknown {
            // Check if packageManager contradicts an existing lockfile
            let compatible = match (pm, lockfile_type) {
                (_, LockfileType::None) => true,
                (PackageManager::Npm, LockfileType::PackageLock) => true,
                (PackageManager::Pnpm, LockfileType::PnpmLock) => true,
                (PackageManager::YarnClassic | PackageManager::YarnBerry, LockfileType::YarnLock) => {
                    true
                }
                _ => false,
            };
            if !compatible {
                return Ok(PackageDetection {
                    name,
                    package_manager: PackageManager::Ambiguous,
                    lockfile_type,
                    has_workspaces,
                    package_manager_field: pm_field.clone(),
                    conflict_detail: Some(format!(
                        "package.json specifies \"packageManager\": \"{spec}\", which conflicts with lockfile \"{}\".",
                        lockfile_type.as_str()
                    )),
                });
            }
            return Ok(PackageDetection {
                name,
                package_manager: pm,
                lockfile_type,
                has_workspaces,
                package_manager_field: pm_field,
                conflict_detail: None,
            });
        }
    }

    // Priority 3: lockfiles
    let package_manager = match lockfile_type {
        LockfileType::PackageLock => PackageManager::Npm,
        LockfileType::PnpmLock => PackageManager::Pnpm,
        LockfileType::YarnLock => detect_yarn_flavor(project_dir),
        LockfileType::Multiple => PackageManager::Ambiguous,
        LockfileType::None => PackageManager::Unknown,
    };

    Ok(PackageDetection {
        name,
        package_manager,
        lockfile_type,
        has_workspaces,
        package_manager_field: pm_field,
        conflict_detail: None,
    })
}

fn parse_package_manager_field(spec: &str, project_dir: &Path) -> PackageManager {
    let lower = spec.to_lowercase();
    if lower.starts_with("npm@") || lower == "npm" {
        return PackageManager::Npm;
    }
    if lower.starts_with("pnpm@") || lower == "pnpm" {
        return PackageManager::Pnpm;
    }
    if lower.starts_with("yarn@") || lower == "yarn" {
        if let Some(ver) = lower.strip_prefix("yarn@") {
            let major = ver
                .split('.')
                .next()
                .and_then(|m| m.parse::<u32>().ok())
                .unwrap_or(1);
            return if major >= 2 {
                PackageManager::YarnBerry
            } else {
                PackageManager::YarnClassic
            };
        }
        return detect_yarn_flavor(project_dir);
    }
    PackageManager::Unknown
}

fn detect_yarn_flavor(project_dir: &Path) -> PackageManager {
    if project_dir.join(".yarnrc.yml").is_file() || project_dir.join(".yarn/releases").is_dir() {
        return PackageManager::YarnBerry;
    }
    PackageManager::YarnClassic
}

pub fn enriched_path() -> String {
    let mut parts: Vec<String> = Vec::new();
    let home = home_dir();

    // Prepend common macOS developer toolchain locations
    let nvm_versions = home.join(".nvm/versions/node");
    if let Ok(entries) = fs::read_dir(&nvm_versions) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("bin"))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        versions.reverse();
        for v in versions {
            parts.push(v.to_string_lossy().into_owned());
        }
    }

    for candidate in [
        home.join(".volta/bin"),
        home.join(".fnm/aliases/default/bin"),
        home.join(".asdf/shims"),
        home.join(".local/share/pnpm"),
        home.join(".yarn/bin"),
        home.join(".local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ] {
        if candidate.is_dir() {
            parts.push(candidate.to_string_lossy().into_owned());
        }
    }

    if let Ok(existing) = std::env::var("PATH") {
        for p in existing.split(':') {
            if !p.is_empty() && !parts.iter().any(|x| x == p) {
                parts.push(p.to_string());
            }
        }
    }
    parts.join(":")
}

pub fn resolve_binary(bin: &str) -> Option<PathBuf> {
    let path_env = enriched_path();
    for dir in path_env.split(':') {
        let candidate = Path::new(dir).join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn is_binary_available(bin: &str) -> bool {
    resolve_binary(bin).is_some()
}

pub fn install_command_spec(pm: PackageManager) -> Result<(&'static str, &'static [&'static str])> {
    match pm {
        PackageManager::Npm => Ok(("npm", &["ci"])),
        PackageManager::Pnpm => Ok(("pnpm", &["install", "--frozen-lockfile"])),
        PackageManager::YarnClassic => Ok(("yarn", &["install", "--frozen-lockfile"])),
        PackageManager::YarnBerry => Ok(("yarn", &["install", "--immutable"])),
        PackageManager::Ambiguous => Err(NhError::Unsupported(
            "ambiguous package manager or conflicting lockfiles; resolve manually".into(),
        )),
        PackageManager::Unknown => Err(NhError::Unsupported(
            "no supported package manager or lockfile detected; a lockfile is required for safe restoration".into(),
        )),
    }
}

pub fn run_reproducible_install(
    project_dir: &Path,
    pm: PackageManager,
    timeout_secs: u64,
) -> Result<String> {
    let (bin_name, args) = install_command_spec(pm)?;
    let bin_path = resolve_binary(bin_name).ok_or_else(|| {
        NhError::PackageManager(format!(
            "'{bin_name}' executable was not found in PATH; install {bin_name} first"
        ))
    })?;

    // Verify lockfile exists before installing
    let lockfile_ok = match pm {
        PackageManager::Npm => {
            project_dir.join("package-lock.json").is_file()
                || project_dir.join("npm-shrinkwrap.json").is_file()
        }
        PackageManager::Pnpm => project_dir.join("pnpm-lock.yaml").is_file(),
        PackageManager::YarnClassic | PackageManager::YarnBerry => {
            project_dir.join("yarn.lock").is_file()
        }
        _ => false,
    };
    if !lockfile_ok {
        return Err(NhError::PackageManager(format!(
            "required lockfile missing in {} for {}",
            project_dir.display(),
            pm.display_name()
        )));
    }

    let path_env = enriched_path();
    let mut child = Command::new(&bin_path)
        .args(args)
        .current_dir(project_dir)
        .env("PATH", &path_env)
        .env("NODE_HIBERNATE_ACTIVE", "1")
        .env("CI", "true")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| NhError::PackageManager(format!("failed to start {bin_name}: {e}")))?;

    let mut stdout_handle = child.stdout.take();
    let mut stderr_handle = child.stderr.take();

    let out_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(ref mut r) = stdout_handle {
            let _ = r.read_to_string(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(ref mut r) = stderr_handle {
            let _ = r.read_to_string(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(30));
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(NhError::PackageManager(format!(
                        "{bin_name} install timed out after {timeout_secs}s"
                    )));
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(NhError::PackageManager(format!(
                    "error waiting for {bin_name}: {e}"
                )));
            }
        }
    };

    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();

    if !status.success() {
        let combined = format!("{stderr}\n{stdout}").trim().to_string();
        let snippet: String = combined.chars().take(1200).collect();
        return Err(NhError::PackageManager(format!(
            "{bin_name} {} failed (exit {}): {}",
            args.join(" "),
            status.code().unwrap_or(-1),
            snippet
        )));
    }

    Ok(format!("{} {} completed", bin_name, args.join(" ")))
}
