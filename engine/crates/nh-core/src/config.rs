use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    PathBuf::from("/tmp")
}

pub fn app_support_dir() -> PathBuf {
    for var in ["NODEVAC_DATA_DIR", "NODE_HIBERNATE_DATA_DIR"] {
        if let Ok(custom) = std::env::var(var) {
            if !custom.is_empty() {
                return PathBuf::from(custom);
            }
        }
    }
    home_dir()
        .join("Library")
        .join("Application Support")
        .join("NodeVac")
}

pub fn logs_dir() -> PathBuf {
    for var in ["NODEVAC_LOGS_DIR", "NODE_HIBERNATE_LOGS_DIR"] {
        if let Ok(custom) = std::env::var(var) {
            if !custom.is_empty() {
                return PathBuf::from(custom);
            }
        }
    }
    home_dir()
        .join("Library")
        .join("Logs")
        .join("NodeVac")
}

pub fn db_path() -> PathBuf {
    app_support_dir().join("nodevac.db")
}

pub fn socket_path() -> PathBuf {
    app_support_dir().join("daemon.sock")
}

pub fn pid_file_path() -> PathBuf {
    app_support_dir().join("daemon.pid")
}

pub fn ensure_app_dirs() -> std::io::Result<()> {
    let support = app_support_dir();
    fs::create_dir_all(&support)?;
    fs::create_dir_all(logs_dir())?;

    // Migrate legacy NodeHibernate database on first NodeVac run if no custom dir is set
    let is_custom = std::env::var("NODEVAC_DATA_DIR").is_ok()
        || std::env::var("NODE_HIBERNATE_DATA_DIR").is_ok();
    let target_db = support.join("nodevac.db");
    if !is_custom && !target_db.exists() {
        let legacy_dir = home_dir()
            .join("Library")
            .join("Application Support")
            .join("NodeHibernate");
        let legacy_db = legacy_dir.join("node-hibernate.db");
        if legacy_db.exists() {
            let _ = fs::copy(&legacy_db, &target_db);
            for suffix in ["-wal", "-shm"] {
                let src_extra = legacy_dir.join(format!("node-hibernate.db{suffix}"));
                if src_extra.exists() {
                    let _ = fs::copy(&src_extra, support.join(format!("nodevac.db{suffix}")));
                }
            }
        }
    }
    Ok(())
}

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024; // 2 MB
const MAX_ROTATED_FILES: usize = 3;

static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub fn log_message(level: &str, msg: &str) {
    let lock = LOG_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = match lock.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };

    let dir = logs_dir();
    let _ = fs::create_dir_all(&dir);
    let log_file = dir.join("nodevac.log");

    rotate_if_needed(&log_file);

    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_file) {
        let ts = now_unix();
        let _ = writeln!(f, "[{ts}] [{level}] {msg}");
    }
}

fn rotate_if_needed(path: &Path) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.len() < MAX_LOG_BYTES {
        return;
    }

    for i in (1..=MAX_ROTATED_FILES).rev() {
        let src = if i == 1 {
            path.to_path_buf()
        } else {
            path.with_extension(format!("log.{}", i - 1))
        };
        let dst = path.with_extension(format!("log.{i}"));
        if src.exists() {
            let _ = fs::rename(&src, &dst);
        }
    }
    let _ = File::create(path);
}

pub fn log_info(msg: &str) {
    log_message("INFO", msg);
}

pub fn log_warn(msg: &str) {
    log_message("WARN", msg);
}

pub fn log_error(msg: &str) {
    log_message("ERROR", msg);
}
