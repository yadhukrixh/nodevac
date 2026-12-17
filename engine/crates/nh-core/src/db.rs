use crate::config::now_unix;
use crate::models::{
    AppConfig, LifecycleState, LockfileType, OperationLog, OverviewStats, PackageManager, Project,
    WatchRoot,
};
use crate::{NhError, Result};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::path::Path;
use std::ptr;
use std::sync::Mutex;

#[repr(C)]
struct Sqlite3 {
    _private: [u8; 0],
}

#[repr(C)]
struct Sqlite3Stmt {
    _private: [u8; 0],
}

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
const SQLITE_OPEN_FULLMUTEX: c_int = 0x0001_0000;

extern "C" {
    fn sqlite3_open_v2(
        filename: *const c_char,
        pp_db: *mut *mut Sqlite3,
        flags: c_int,
        z_vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close_v2(db: *mut Sqlite3) -> c_int;
    fn sqlite3_busy_timeout(db: *mut Sqlite3, ms: c_int) -> c_int;
    fn sqlite3_exec(
        db: *mut Sqlite3,
        sql: *const c_char,
        callback: *const c_void,
        arg: *mut c_void,
        errmsg: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_free(ptr: *mut c_void);
    fn sqlite3_errmsg(db: *mut Sqlite3) -> *const c_char;
    fn sqlite3_last_insert_rowid(db: *mut Sqlite3) -> i64;
    fn sqlite3_prepare_v2(
        db: *mut Sqlite3,
        z_sql: *const c_char,
        n_byte: c_int,
        pp_stmt: *mut *mut Sqlite3Stmt,
        pz_tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_finalize(stmt: *mut Sqlite3Stmt) -> c_int;
    fn sqlite3_bind_int64(stmt: *mut Sqlite3Stmt, idx: c_int, val: i64) -> c_int;
    fn sqlite3_bind_text(
        stmt: *mut Sqlite3Stmt,
        idx: c_int,
        val: *const c_char,
        n_bytes: c_int,
        destructor: isize,
    ) -> c_int;
    fn sqlite3_bind_null(stmt: *mut Sqlite3Stmt, idx: c_int) -> c_int;
    fn sqlite3_column_int64(stmt: *mut Sqlite3Stmt, col: c_int) -> i64;
    fn sqlite3_column_text(stmt: *mut Sqlite3Stmt, col: c_int) -> *const c_char;
    fn sqlite3_column_type(stmt: *mut Sqlite3Stmt, col: c_int) -> c_int;
}

const SQLITE_NULL: c_int = 5;
const SQLITE_TRANSIENT: isize = -1;

struct RawDb {
    handle: *mut Sqlite3,
}

unsafe impl Send for RawDb {}

impl Drop for RawDb {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                sqlite3_close_v2(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

pub struct Database {
    inner: Mutex<RawDb>,
}

struct StmtGuard(*mut Sqlite3Stmt);

impl Drop for StmtGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                sqlite3_finalize(self.0);
            }
        }
    }
}

enum SqlVal {
    Null,
    Int(i64),
    Text(String),
}

impl From<i64> for SqlVal {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}

impl From<bool> for SqlVal {
    fn from(v: bool) -> Self {
        Self::Int(if v { 1 } else { 0 })
    }
}

impl From<u64> for SqlVal {
    fn from(v: u64) -> Self {
        Self::Int(v.min(i64::MAX as u64) as i64)
    }
}

impl From<&str> for SqlVal {
    fn from(v: &str) -> Self {
        Self::Text(v.to_string())
    }
}

impl From<String> for SqlVal {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}

impl<T: Into<SqlVal>> From<Option<T>> for SqlVal {
    fn from(v: Option<T>) -> Self {
        match v {
            Some(inner) => inner.into(),
            None => Self::Null,
        }
    }
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let c_path = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|e| NhError::Database(e.to_string()))?;
        let mut handle: *mut Sqlite3 = ptr::null_mut();
        let flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_FULLMUTEX;
        let rc = unsafe { sqlite3_open_v2(c_path.as_ptr(), &mut handle, flags, ptr::null()) };
        if rc != SQLITE_OK || handle.is_null() {
            let msg = if !handle.is_null() {
                let s = unsafe { CStr::from_ptr(sqlite3_errmsg(handle)) }
                    .to_string_lossy()
                    .into_owned();
                unsafe { sqlite3_close_v2(handle) };
                s
            } else {
                format!("sqlite3_open_v2 failed with code {rc}")
            };
            return Err(NhError::Database(msg));
        }

        unsafe {
            sqlite3_busy_timeout(handle, 5000);
        }

        let db = Self {
            inner: Mutex::new(RawDb { handle }),
        };
        db.init_schema()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::open(Path::new(":memory:"))
    }

    fn exec_batch(&self, sql: &str) -> Result<()> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let c_sql = CString::new(sql).map_err(|e| NhError::Database(e.to_string()))?;
        let mut err_msg: *mut c_char = ptr::null_mut();
        let rc = unsafe {
            sqlite3_exec(
                guard.handle,
                c_sql.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                &mut err_msg,
            )
        };
        if rc != SQLITE_OK {
            let msg = if !err_msg.is_null() {
                let s = unsafe { CStr::from_ptr(err_msg) }
                    .to_string_lossy()
                    .into_owned();
                unsafe { sqlite3_free(err_msg as *mut c_void) };
                s
            } else {
                Self::last_error_locked(guard.handle)
            };
            return Err(NhError::Database(msg));
        }
        Ok(())
    }

    fn last_error_locked(handle: *mut Sqlite3) -> String {
        unsafe {
            let ptr = sqlite3_errmsg(handle);
            if ptr.is_null() {
                "unknown sqlite error".to_string()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }

    fn prepare_and_bind(
        handle: *mut Sqlite3,
        sql: &str,
        params: &[SqlVal],
    ) -> Result<StmtGuard> {
        let c_sql = CString::new(sql).map_err(|e| NhError::Database(e.to_string()))?;
        let mut stmt: *mut Sqlite3Stmt = ptr::null_mut();
        let rc = unsafe {
            sqlite3_prepare_v2(handle, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut())
        };
        if rc != SQLITE_OK || stmt.is_null() {
            return Err(NhError::Database(Self::last_error_locked(handle)));
        }
        let guard = StmtGuard(stmt);
        for (idx, val) in params.iter().enumerate() {
            let col = (idx + 1) as c_int;
            let brc = match val {
                SqlVal::Null => unsafe { sqlite3_bind_null(guard.0, col) },
                SqlVal::Int(i) => unsafe { sqlite3_bind_int64(guard.0, col, *i) },
                SqlVal::Text(s) => {
                    let bytes = s.as_bytes();
                    let c_ptr = if bytes.is_empty() {
                        b"\0".as_ptr() as *const c_char
                    } else {
                        bytes.as_ptr() as *const c_char
                    };
                    unsafe {
                        sqlite3_bind_text(
                            guard.0,
                            col,
                            c_ptr,
                            bytes.len() as c_int,
                            SQLITE_TRANSIENT,
                        )
                    }
                }
            };
            if brc != SQLITE_OK {
                return Err(NhError::Database(Self::last_error_locked(handle)));
            }
        }
        Ok(guard)
    }

    fn execute(&self, sql: &str, params: &[SqlVal]) -> Result<i64> {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let stmt = Self::prepare_and_bind(guard.handle, sql, params)?;
        let rc = unsafe { sqlite3_step(stmt.0) };
        if rc != SQLITE_DONE && rc != SQLITE_ROW {
            return Err(NhError::Database(Self::last_error_locked(guard.handle)));
        }
        Ok(unsafe { sqlite3_last_insert_rowid(guard.handle) })
    }

    fn query_map<T, F>(&self, sql: &str, params: &[SqlVal], mut f: F) -> Result<Vec<T>>
    where
        F: FnMut(&Row) -> Result<T>,
    {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let stmt = Self::prepare_and_bind(guard.handle, sql, params)?;
        let mut results = Vec::new();
        loop {
            let rc = unsafe { sqlite3_step(stmt.0) };
            if rc == SQLITE_ROW {
                let row = Row(stmt.0);
                results.push(f(&row)?);
            } else if rc == SQLITE_DONE {
                break;
            } else {
                return Err(NhError::Database(Self::last_error_locked(guard.handle)));
            }
        }
        Ok(results)
    }

    fn init_schema(&self) -> Result<()> {
        self.exec_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS watch_roots (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL UNIQUE,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS projects (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                path TEXT NOT NULL UNIQUE,
                canonical_path TEXT NOT NULL UNIQUE,
                volume_id TEXT NOT NULL,
                mount_point TEXT NOT NULL,
                package_manager TEXT NOT NULL,
                lockfile_type TEXT NOT NULL,
                state TEXT NOT NULL,
                node_modules_exists INTEGER NOT NULL DEFAULT 0,
                logical_bytes INTEGER NOT NULL DEFAULT 0,
                allocated_bytes INTEGER NOT NULL DEFAULT 0,
                reclaimable_bytes INTEGER NOT NULL DEFAULT 0,
                last_reclaimed_bytes INTEGER NOT NULL DEFAULT 0,
                package_count INTEGER NOT NULL DEFAULT 0,
                has_symlinks INTEGER NOT NULL DEFAULT 0,
                has_hardlinks INTEGER NOT NULL DEFAULT 0,
                last_activity_at INTEGER NOT NULL,
                last_hibernated_at INTEGER,
                last_restored_at INTEGER,
                inactivity_threshold_secs INTEGER,
                excluded_auto INTEGER NOT NULL DEFAULT 0,
                protected_until INTEGER,
                is_monorepo INTEGER NOT NULL DEFAULT 0,
                monorepo_reason TEXT,
                is_trusted INTEGER NOT NULL DEFAULT 0,
                last_error TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS operation_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id INTEGER,
                project_name TEXT NOT NULL,
                operation TEXT NOT NULL,
                status TEXT NOT NULL,
                bytes_delta INTEGER NOT NULL DEFAULT 0,
                message TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )?;
        Ok(())
    }

    pub fn get_config(&self) -> Result<AppConfig> {
        let rows = self.query_map("SELECT key, value FROM settings", &[], |r| {
            Ok((r.text(0), r.text(1)))
        })?;
        let mut cfg = AppConfig::default();
        for (k, v) in rows {
            match k.as_str() {
                "auto_hibernate_enabled" => cfg.auto_hibernate_enabled = v == "true",
                "default_inactivity_secs" => {
                    if let Ok(n) = v.parse::<i64>() {
                        cfg.default_inactivity_secs = n.max(10);
                    }
                }
                "monitor_interval_secs" => {
                    if let Ok(n) = v.parse::<u64>() {
                        cfg.monitor_interval_secs = n.max(2);
                    }
                }
                "install_timeout_secs" => {
                    if let Ok(n) = v.parse::<u64>() {
                        cfg.install_timeout_secs = n.max(30);
                    }
                }
                "notify_on_hibernate" => cfg.notify_on_hibernate = v == "true",
                "notify_on_restore" => cfg.notify_on_restore = v == "true",
                "notify_on_error" => cfg.notify_on_error = v == "true",
                "daemon_paused" => cfg.daemon_paused = v == "true",
                _ => {}
            }
        }
        Ok(cfg)
    }

    pub fn save_config(&self, cfg: &AppConfig) -> Result<()> {
        let pairs = [
            ("auto_hibernate_enabled", cfg.auto_hibernate_enabled.to_string()),
            ("default_inactivity_secs", cfg.default_inactivity_secs.to_string()),
            ("monitor_interval_secs", cfg.monitor_interval_secs.to_string()),
            ("install_timeout_secs", cfg.install_timeout_secs.to_string()),
            ("notify_on_hibernate", cfg.notify_on_hibernate.to_string()),
            ("notify_on_restore", cfg.notify_on_restore.to_string()),
            ("notify_on_error", cfg.notify_on_error.to_string()),
            ("daemon_paused", cfg.daemon_paused.to_string()),
        ];
        for (k, v) in pairs {
            self.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                &[k.into(), v.into()],
            )?;
        }
        Ok(())
    }

    pub fn add_watch_root(&self, path: &str) -> Result<WatchRoot> {
        let now = now_unix();
        self.execute(
            "INSERT OR IGNORE INTO watch_roots (path, created_at) VALUES (?1, ?2)",
            &[path.into(), now.into()],
        )?;
        let mut rows = self.query_map(
            "SELECT id, path, created_at FROM watch_roots WHERE path = ?1",
            &[path.into()],
            |r| {
                Ok(WatchRoot {
                    id: r.i64(0),
                    path: r.text(1),
                    created_at: r.i64(2),
                })
            },
        )?;
        rows.pop()
            .ok_or_else(|| NhError::Database("failed to read watch root".into()))
    }

    pub fn list_watch_roots(&self) -> Result<Vec<WatchRoot>> {
        self.query_map(
            "SELECT id, path, created_at FROM watch_roots ORDER BY path ASC",
            &[],
            |r| {
                Ok(WatchRoot {
                    id: r.i64(0),
                    path: r.text(1),
                    created_at: r.i64(2),
                })
            },
        )
    }

    pub fn remove_watch_root(&self, path: &str) -> Result<()> {
        self.execute("DELETE FROM watch_roots WHERE path = ?1", &[path.into()])?;
        Ok(())
    }

    pub fn upsert_project(&self, p: &Project) -> Result<Project> {
        let now = now_unix();
        self.execute(
            "INSERT INTO projects (
                name, path, canonical_path, volume_id, mount_point,
                package_manager, lockfile_type, state, node_modules_exists,
                logical_bytes, allocated_bytes, reclaimable_bytes, last_reclaimed_bytes,
                package_count, has_symlinks, has_hardlinks, last_activity_at,
                last_hibernated_at, last_restored_at, inactivity_threshold_secs,
                excluded_auto, protected_until, is_monorepo, monorepo_reason,
                is_trusted, last_error, created_at, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17,
                ?18, ?19, ?20,
                ?21, ?22, ?23, ?24,
                ?25, ?26, ?27, ?28
            )
            ON CONFLICT(canonical_path) DO UPDATE SET
                name = excluded.name,
                path = excluded.path,
                volume_id = excluded.volume_id,
                mount_point = excluded.mount_point,
                package_manager = excluded.package_manager,
                lockfile_type = excluded.lockfile_type,
                state = excluded.state,
                node_modules_exists = excluded.node_modules_exists,
                logical_bytes = excluded.logical_bytes,
                allocated_bytes = excluded.allocated_bytes,
                reclaimable_bytes = excluded.reclaimable_bytes,
                package_count = excluded.package_count,
                has_symlinks = excluded.has_symlinks,
                has_hardlinks = excluded.has_hardlinks,
                is_monorepo = excluded.is_monorepo,
                monorepo_reason = excluded.monorepo_reason,
                excluded_auto = CASE
                    WHEN excluded.is_monorepo = 1 THEN 1
                    ELSE projects.excluded_auto
                END,
                last_error = excluded.last_error,
                updated_at = excluded.updated_at",
            &[
                p.name.clone().into(),
                p.path.clone().into(),
                p.canonical_path.clone().into(),
                p.volume_id.clone().into(),
                p.mount_point.clone().into(),
                p.package_manager.as_str().into(),
                p.lockfile_type.as_str().into(),
                p.state.as_str().into(),
                p.node_modules_exists.into(),
                p.logical_bytes.into(),
                p.allocated_bytes.into(),
                p.reclaimable_bytes.into(),
                p.last_reclaimed_bytes.into(),
                p.package_count.into(),
                p.has_symlinks.into(),
                p.has_hardlinks.into(),
                p.last_activity_at.into(),
                p.last_hibernated_at.into(),
                p.last_restored_at.into(),
                p.inactivity_threshold_secs.into(),
                p.excluded_auto.into(),
                p.protected_until.into(),
                p.is_monorepo.into(),
                p.monorepo_reason.clone().into(),
                p.is_trusted.into(),
                p.last_error.clone().into(),
                now.into(),
                now.into(),
            ],
        )?;
        self.get_project_by_canonical_path(&p.canonical_path)?
            .ok_or_else(|| NhError::Database("failed to reload upserted project".into()))
    }

    pub fn update_project(&self, p: &Project) -> Result<()> {
        let now = now_unix();
        self.execute(
            "UPDATE projects SET
                name = ?1,
                volume_id = ?2,
                mount_point = ?3,
                package_manager = ?4,
                lockfile_type = ?5,
                state = ?6,
                node_modules_exists = ?7,
                logical_bytes = ?8,
                allocated_bytes = ?9,
                reclaimable_bytes = ?10,
                last_reclaimed_bytes = ?11,
                package_count = ?12,
                has_symlinks = ?13,
                has_hardlinks = ?14,
                last_activity_at = ?15,
                last_hibernated_at = ?16,
                last_restored_at = ?17,
                inactivity_threshold_secs = ?18,
                excluded_auto = ?19,
                protected_until = ?20,
                is_monorepo = ?21,
                monorepo_reason = ?22,
                is_trusted = ?23,
                last_error = ?24,
                updated_at = ?25
            WHERE id = ?26",
            &[
                p.name.clone().into(),
                p.volume_id.clone().into(),
                p.mount_point.clone().into(),
                p.package_manager.as_str().into(),
                p.lockfile_type.as_str().into(),
                p.state.as_str().into(),
                p.node_modules_exists.into(),
                p.logical_bytes.into(),
                p.allocated_bytes.into(),
                p.reclaimable_bytes.into(),
                p.last_reclaimed_bytes.into(),
                p.package_count.into(),
                p.has_symlinks.into(),
                p.has_hardlinks.into(),
                p.last_activity_at.into(),
                p.last_hibernated_at.into(),
                p.last_restored_at.into(),
                p.inactivity_threshold_secs.into(),
                p.excluded_auto.into(),
                p.protected_until.into(),
                p.is_monorepo.into(),
                p.monorepo_reason.clone().into(),
                p.is_trusted.into(),
                p.last_error.clone().into(),
                now.into(),
                p.id.into(),
            ],
        )?;
        Ok(())
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        self.query_map(
            "SELECT
                id, name, path, canonical_path, volume_id, mount_point,
                package_manager, lockfile_type, state, node_modules_exists,
                logical_bytes, allocated_bytes, reclaimable_bytes, last_reclaimed_bytes,
                package_count, has_symlinks, has_hardlinks, last_activity_at,
                last_hibernated_at, last_restored_at, inactivity_threshold_secs,
                excluded_auto, protected_until, is_monorepo, monorepo_reason,
                is_trusted, last_error, created_at, updated_at
             FROM projects
             ORDER BY name COLLATE NOCASE ASC",
            &[],
            Self::row_to_project,
        )
    }

    pub fn get_project_by_id(&self, id: i64) -> Result<Option<Project>> {
        let mut rows = self.query_map(
            "SELECT
                id, name, path, canonical_path, volume_id, mount_point,
                package_manager, lockfile_type, state, node_modules_exists,
                logical_bytes, allocated_bytes, reclaimable_bytes, last_reclaimed_bytes,
                package_count, has_symlinks, has_hardlinks, last_activity_at,
                last_hibernated_at, last_restored_at, inactivity_threshold_secs,
                excluded_auto, protected_until, is_monorepo, monorepo_reason,
                is_trusted, last_error, created_at, updated_at
             FROM projects WHERE id = ?1",
            &[id.into()],
            Self::row_to_project,
        )?;
        Ok(rows.pop())
    }

    pub fn get_project_by_canonical_path(&self, cpath: &str) -> Result<Option<Project>> {
        let mut rows = self.query_map(
            "SELECT
                id, name, path, canonical_path, volume_id, mount_point,
                package_manager, lockfile_type, state, node_modules_exists,
                logical_bytes, allocated_bytes, reclaimable_bytes, last_reclaimed_bytes,
                package_count, has_symlinks, has_hardlinks, last_activity_at,
                last_hibernated_at, last_restored_at, inactivity_threshold_secs,
                excluded_auto, protected_until, is_monorepo, monorepo_reason,
                is_trusted, last_error, created_at, updated_at
             FROM projects WHERE canonical_path = ?1",
            &[cpath.into()],
            Self::row_to_project,
        )?;
        Ok(rows.pop())
    }

    pub fn find_project(&self, query: &str) -> Result<Option<Project>> {
        if let Ok(id) = query.parse::<i64>() {
            if let Some(p) = self.get_project_by_id(id)? {
                return Ok(Some(p));
            }
        }
        let projects = self.list_projects()?;
        if let Some(p) = projects.iter().find(|p| p.path == query || p.canonical_path == query) {
            return Ok(Some(p.clone()));
        }
        if let Ok(canon) = std::fs::canonicalize(query) {
            let s = canon.to_string_lossy();
            if let Some(p) = projects.iter().find(|p| p.canonical_path == s.as_ref()) {
                return Ok(Some(p.clone()));
            }
        }
        // Match by exact name (case-sensitive first, then insensitive)
        if let Some(p) = projects.iter().find(|p| p.name == query) {
            return Ok(Some(p.clone()));
        }
        let lower = query.to_lowercase();
        let matches: Vec<_> = projects
            .into_iter()
            .filter(|p| p.name.to_lowercase() == lower)
            .collect();
        if matches.len() == 1 {
            return Ok(matches.into_iter().next());
        }
        if matches.len() > 1 {
            return Err(NhError::InvalidInput(format!(
                "multiple projects named '{query}'; specify full path or project ID"
            )));
        }
        Ok(None)
    }

    pub fn find_project_for_cwd(&self, cwd: &Path) -> Result<Option<Project>> {
        let canon = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let projects = self.list_projects()?;
        // Pick the deepest registered project containing `canon`
        let mut best: Option<Project> = None;
        for p in projects {
            let p_path = Path::new(&p.canonical_path);
            if canon == p_path || canon.starts_with(p_path) {
                match &best {
                    Some(prev) if prev.canonical_path.len() >= p.canonical_path.len() => {}
                    _ => best = Some(p),
                }
            }
        }
        Ok(best)
    }

    pub fn remove_project(&self, id: i64) -> Result<()> {
        self.execute("DELETE FROM projects WHERE id = ?1", &[id.into()])?;
        Ok(())
    }

    pub fn add_log(
        &self,
        project_id: Option<i64>,
        project_name: &str,
        operation: &str,
        status: &str,
        bytes_delta: i64,
        message: &str,
    ) -> Result<()> {
        let now = now_unix();
        self.execute(
            "INSERT INTO operation_logs
                (project_id, project_name, operation, status, bytes_delta, message, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            &[
                project_id.into(),
                project_name.into(),
                operation.into(),
                status.into(),
                bytes_delta.into(),
                message.into(),
                now.into(),
            ],
        )?;
        // Keep operation log table bounded
        let _ = self.execute(
            "DELETE FROM operation_logs WHERE id NOT IN (
                SELECT id FROM operation_logs ORDER BY id DESC LIMIT 500
             )",
            &[],
        );
        Ok(())
    }

    pub fn list_logs(&self, limit: i64) -> Result<Vec<OperationLog>> {
        self.query_map(
            "SELECT id, project_id, project_name, operation, status, bytes_delta, message, created_at
             FROM operation_logs ORDER BY id DESC LIMIT ?1",
            &[limit.clamp(1, 500).into()],
            |r| {
                Ok(OperationLog {
                    id: r.i64(0),
                    project_id: r.opt_i64(1),
                    project_name: r.text(2),
                    operation: r.text(3),
                    status: r.text(4),
                    bytes_delta: r.i64(5),
                    message: r.text(6),
                    created_at: r.i64(7),
                })
            },
        )
    }

    pub fn compute_overview(&self) -> Result<OverviewStats> {
        let projects = self.list_projects()?;
        let mut stats = OverviewStats {
            total_projects: projects.len(),
            ..Default::default()
        };
        for p in projects {
            match p.state {
                LifecycleState::Active => stats.active_count += 1,
                LifecycleState::Idle => stats.idle_count += 1,
                LifecycleState::Hibernated => stats.hibernated_count += 1,
                LifecycleState::Unavailable => stats.unavailable_count += 1,
                LifecycleState::Error => stats.error_count += 1,
                LifecycleState::Hibernating | LifecycleState::Restoring => {}
            }
            stats.total_logical_bytes = stats.total_logical_bytes.saturating_add(p.logical_bytes);
            stats.total_allocated_bytes =
                stats.total_allocated_bytes.saturating_add(p.allocated_bytes);
            stats.total_reclaimable_bytes =
                stats.total_reclaimable_bytes.saturating_add(p.reclaimable_bytes);
            if !p.node_modules_exists && p.last_reclaimed_bytes > 0 {
                stats.total_reclaimed_bytes =
                    stats.total_reclaimed_bytes.saturating_add(p.last_reclaimed_bytes);
            }
        }
        Ok(stats)
    }

    fn row_to_project(r: &Row) -> Result<Project> {
        Ok(Project {
            id: r.i64(0),
            name: r.text(1),
            path: r.text(2),
            canonical_path: r.text(3),
            volume_id: r.text(4),
            mount_point: r.text(5),
            package_manager: PackageManager::from_str(&r.text(6)),
            lockfile_type: LockfileType::from_str(&r.text(7)),
            state: LifecycleState::from_str(&r.text(8)),
            node_modules_exists: r.i64(9) != 0,
            logical_bytes: r.i64(10).max(0) as u64,
            allocated_bytes: r.i64(11).max(0) as u64,
            reclaimable_bytes: r.i64(12).max(0) as u64,
            last_reclaimed_bytes: r.i64(13).max(0) as u64,
            package_count: r.i64(14).max(0) as u64,
            has_symlinks: r.i64(15) != 0,
            has_hardlinks: r.i64(16) != 0,
            last_activity_at: r.i64(17),
            last_hibernated_at: r.opt_i64(18),
            last_restored_at: r.opt_i64(19),
            inactivity_threshold_secs: r.opt_i64(20),
            excluded_auto: r.i64(21) != 0,
            protected_until: r.opt_i64(22),
            is_monorepo: r.i64(23) != 0,
            monorepo_reason: r.opt_text(24),
            is_trusted: r.i64(25) != 0,
            last_error: r.opt_text(26),
            active_processes: Vec::new(),
            created_at: r.i64(27),
            updated_at: r.i64(28),
        })
    }
}

struct Row(*mut Sqlite3Stmt);

impl Row {
    fn i64(&self, col: c_int) -> i64 {
        unsafe { sqlite3_column_int64(self.0, col) }
    }

    fn opt_i64(&self, col: c_int) -> Option<i64> {
        if unsafe { sqlite3_column_type(self.0, col) } == SQLITE_NULL {
            None
        } else {
            Some(self.i64(col))
        }
    }

    fn text(&self, col: c_int) -> String {
        let ptr = unsafe { sqlite3_column_text(self.0, col) };
        if ptr.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned()
        }
    }

    fn opt_text(&self, col: c_int) -> Option<String> {
        if unsafe { sqlite3_column_type(self.0, col) } == SQLITE_NULL {
            None
        } else {
            Some(self.text(col))
        }
    }
}
