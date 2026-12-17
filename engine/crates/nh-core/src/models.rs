use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LifecycleState {
    Active,
    Idle,
    Hibernating,
    Hibernated,
    Restoring,
    Error,
    Unavailable,
}

impl LifecycleState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "ACTIVE",
            Self::Idle => "IDLE",
            Self::Hibernating => "HIBERNATING",
            Self::Hibernated => "HIBERNATED",
            Self::Restoring => "RESTORING",
            Self::Error => "ERROR",
            Self::Unavailable => "UNAVAILABLE",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "ACTIVE" => Self::Active,
            "IDLE" => Self::Idle,
            "HIBERNATING" => Self::Hibernating,
            "HIBERNATED" => Self::Hibernated,
            "RESTORING" => Self::Restoring,
            "ERROR" => Self::Error,
            "UNAVAILABLE" => Self::Unavailable,
            _ => Self::Error,
        }
    }
}

impl fmt::Display for LifecycleState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageManager {
    Npm,
    Pnpm,
    YarnClassic,
    YarnBerry,
    Ambiguous,
    Unknown,
}

impl PackageManager {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::YarnClassic => "yarn_classic",
            Self::YarnBerry => "yarn_berry",
            Self::Ambiguous => "ambiguous",
            Self::Unknown => "unknown",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::YarnClassic => "Yarn Classic",
            Self::YarnBerry => "Yarn Berry",
            Self::Ambiguous => "Ambiguous",
            Self::Unknown => "Unknown",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "npm" => Self::Npm,
            "pnpm" => Self::Pnpm,
            "yarn_classic" => Self::YarnClassic,
            "yarn_berry" => Self::YarnBerry,
            "ambiguous" => Self::Ambiguous,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockfileType {
    PackageLock,
    PnpmLock,
    YarnLock,
    Multiple,
    None,
}

impl LockfileType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PackageLock => "package-lock.json",
            Self::PnpmLock => "pnpm-lock.yaml",
            Self::YarnLock => "yarn.lock",
            Self::Multiple => "multiple",
            Self::None => "none",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "package-lock.json" => Self::PackageLock,
            "pnpm-lock.yaml" => Self::PnpmLock,
            "yarn.lock" => Self::YarnLock,
            "multiple" => Self::Multiple,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageStats {
    pub node_modules_exists: bool,
    pub node_modules_is_symlink: bool,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub package_count: u64,
    pub has_symlinks: bool,
    pub has_hardlinks: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeInfo {
    pub volume_id: String,
    pub mount_point: String,
    pub fs_type: String,
    pub is_local: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub canonical_path: String,
    pub volume_id: String,
    pub mount_point: String,
    pub package_manager: PackageManager,
    pub lockfile_type: LockfileType,
    pub state: LifecycleState,
    pub node_modules_exists: bool,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub last_reclaimed_bytes: u64,
    pub package_count: u64,
    pub has_symlinks: bool,
    pub has_hardlinks: bool,
    pub last_activity_at: i64,
    pub last_hibernated_at: Option<i64>,
    pub last_restored_at: Option<i64>,
    pub inactivity_threshold_secs: Option<i64>,
    pub excluded_auto: bool,
    pub protected_until: Option<i64>,
    pub is_monorepo: bool,
    pub monorepo_reason: Option<String>,
    pub is_trusted: bool,
    pub last_error: Option<String>,
    pub active_processes: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchRoot {
    pub id: i64,
    pub path: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationLog {
    pub id: i64,
    pub project_id: Option<i64>,
    pub project_name: String,
    pub operation: String,
    pub status: String,
    pub bytes_delta: i64,
    pub message: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub auto_hibernate_enabled: bool,
    pub default_inactivity_secs: i64,
    pub monitor_interval_secs: u64,
    pub install_timeout_secs: u64,
    pub notify_on_hibernate: bool,
    pub notify_on_restore: bool,
    pub notify_on_error: bool,
    pub daemon_paused: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            auto_hibernate_enabled: true,
            default_inactivity_secs: 1800, // 30 minutes
            monitor_interval_secs: 10,
            install_timeout_secs: 600,
            notify_on_hibernate: true,
            notify_on_restore: true,
            notify_on_error: true,
            daemon_paused: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OverviewStats {
    pub total_projects: usize,
    pub active_count: usize,
    pub idle_count: usize,
    pub hibernated_count: usize,
    pub unavailable_count: usize,
    pub error_count: usize,
    pub total_logical_bytes: u64,
    pub total_allocated_bytes: u64,
    pub total_reclaimable_bytes: u64,
    pub total_reclaimed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanReport {
    pub scanned_root: String,
    pub discovered: usize,
    pub updated: usize,
    pub skipped_monorepo: usize,
    pub projects: Vec<Project>,
}
