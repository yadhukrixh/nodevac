pub mod config;
pub mod db;
pub mod discovery;
pub mod fsevents;
pub mod ipc;
pub mod lifecycle;
pub mod models;
pub mod pkg_manager;
pub mod process;
pub mod storage;

use std::fmt;

#[derive(Debug)]
pub enum NhError {
    Io(std::io::Error),
    Database(String),
    InvalidInput(String),
    NotFound(String),
    SafetyViolation(String),
    OperationInProgress(String),
    VolumeUnavailable(String),
    PackageManager(String),
    Unsupported(String),
    Ipc(String),
}

impl fmt::Display for NhError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Database(s) => write!(f, "Database error: {s}"),
            Self::InvalidInput(s) => write!(f, "{s}"),
            Self::NotFound(s) => write!(f, "Not found: {s}"),
            Self::SafetyViolation(s) => write!(f, "Safety check blocked operation: {s}"),
            Self::OperationInProgress(s) => write!(f, "Operation in progress: {s}"),
            Self::VolumeUnavailable(s) => write!(f, "Volume unavailable: {s}"),
            Self::PackageManager(s) => write!(f, "Package manager error: {s}"),
            Self::Unsupported(s) => write!(f, "Unsupported configuration: {s}"),
            Self::Ipc(s) => write!(f, "IPC error: {s}"),
        }
    }
}

impl std::error::Error for NhError {}

impl From<std::io::Error> for NhError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, NhError>;
