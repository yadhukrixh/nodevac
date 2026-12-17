use crate::config::socket_path;
use crate::models::{AppConfig, OperationLog, OverviewStats, Project, ScanReport, WatchRoot};
use crate::{NhError, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcRequest {
    Ping,
    Status,
    ListProjects,
    ScanRoot {
        path: String,
        #[serde(default)]
        trusted: bool,
    },
    RegisterProject {
        path: String,
        #[serde(default)]
        trusted: bool,
    },
    RemoveProject {
        project_id: i64,
    },
    RemoveWatchRoot {
        path: String,
    },
    Hibernate {
        project_id: i64,
        #[serde(default)]
        is_auto: bool,
    },
    Wake {
        project_id: i64,
        #[serde(default)]
        is_auto: bool,
        #[serde(default = "default_true")]
        trust: bool,
    },
    RefreshProject {
        project_id: i64,
    },
    SetExclude {
        project_id: i64,
        excluded: bool,
    },
    SetTrusted {
        project_id: i64,
        trusted: bool,
    },
    SetThreshold {
        project_id: i64,
        threshold_secs: Option<i64>,
    },
    ProtectProject {
        project_id: i64,
        minutes: i64,
    },
    GetConfig,
    SetConfig {
        config: AppConfig,
    },
    ListLogs {
        #[serde(default = "default_log_limit")]
        limit: i64,
    },
    CheckWakeForCwd {
        cwd: String,
    },
    Shutdown,
}

fn default_true() -> bool {
    true
}

fn default_log_limit() -> i64 {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatusPayload {
    pub running: bool,
    pub pid: u32,
    pub uptime_secs: u64,
    pub config: AppConfig,
    pub overview: OverviewStats,
    pub projects: Vec<Project>,
    pub watch_roots: Vec<WatchRoot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CwdWakeInfo {
    pub found: bool,
    pub project: Option<Project>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
pub enum IpcData {
    Pong,
    Status(DaemonStatusPayload),
    Projects {
        overview: OverviewStats,
        projects: Vec<Project>,
    },
    Project(Project),
    Scan(ScanReport),
    Config(AppConfig),
    Logs(Vec<OperationLog>),
    CwdWake(CwdWakeInfo),
    Ok {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub error: Option<String>,
    pub data: Option<IpcData>,
}

impl IpcResponse {
    pub fn success(data: IpcData) -> Self {
        Self {
            ok: true,
            error: None,
            data: Some(data),
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(msg.into()),
            data: None,
        }
    }
}

pub fn send_request(req: &IpcRequest, timeout_secs: u64) -> Result<IpcResponse> {
    send_request_to(&socket_path(), req, timeout_secs)
}

pub fn send_request_to(sock: &Path, req: &IpcRequest, timeout_secs: u64) -> Result<IpcResponse> {
    let mut stream = UnixStream::connect(sock).map_err(|e| {
        NhError::Ipc(format!(
            "cannot connect to node-hibernated at {}: {e}",
            sock.display()
        ))
    })?;
    let dur = Some(Duration::from_secs(timeout_secs.max(2)));
    let _ = stream.set_read_timeout(dur);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let line = serde_json::to_string(req).map_err(|e| NhError::Ipc(e.to_string()))?;
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    let n = reader.read_line(&mut resp_line)?;
    if n == 0 {
        return Err(NhError::Ipc("daemon closed connection without response".into()));
    }
    let resp: IpcResponse =
        serde_json::from_str(&resp_line).map_err(|e| NhError::Ipc(e.to_string()))?;
    Ok(resp)
}
