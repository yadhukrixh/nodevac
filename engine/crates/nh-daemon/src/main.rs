use nh_core::config::{
    ensure_app_dirs, db_path, log_error, log_info, log_warn, now_unix, pid_file_path, socket_path,
};
use nh_core::db::Database;
use nh_core::discovery::{register_single_project, scan_and_register_root};
use nh_core::fsevents::{FsEvent, FsEventWatcher};
use nh_core::ipc::{CwdWakeInfo, DaemonStatusPayload, IpcData, IpcRequest, IpcResponse};
use nh_core::lifecycle::{
    evaluate_projects_tick, hibernate_project, recover_incomplete_operations,
    refresh_project_status, wake_project, OperationLocks,
};
use nh_core::process::detect_active_processes_for_projects;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_signal(_sig: libc::c_int) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

struct DaemonState {
    db: Database,
    locks: OperationLocks,
    started_at: Instant,
    fs_activity: Mutex<HashMap<i64, i64>>,
    watcher_dirty: AtomicBool,
}

fn main() {
    if let Err(e) = ensure_app_dirs() {
        eprintln!("Failed to prepare app directories: {e}");
        std::process::exit(1);
    }

    unsafe {
        libc::signal(
            libc::SIGINT,
            handle_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_signal as *const () as libc::sighandler_t,
        );
    }

    let db = match Database::open(&db_path()) {
        Ok(d) => d,
        Err(e) => {
            log_error(&format!("Failed to open database: {e}"));
            eprintln!("Failed to open database: {e}");
            std::process::exit(1);
        }
    };

    if let Ok(n) = recover_incomplete_operations(&db) {
        if n > 0 {
            log_info(&format!("Crash recovery reconciled {n} incomplete operation(s)"));
        }
    }

    let sock = socket_path();
    if sock.exists() {
        // Check if another daemon is already alive
        if UnixStream::connect(&sock).is_ok() {
            eprintln!("node-hibernated is already running at {}", sock.display());
            std::process::exit(0);
        }
        let _ = fs::remove_file(&sock);
    }

    let listener = match UnixListener::bind(&sock) {
        Ok(l) => l,
        Err(e) => {
            log_error(&format!("Failed to bind IPC socket {}: {e}", sock.display()));
            eprintln!("Failed to bind IPC socket {}: {e}", sock.display());
            std::process::exit(1);
        }
    };
    let _ = fs::set_permissions(&sock, fs::Permissions::from_mode(0o600));
    let _ = listener.set_nonblocking(true);

    let pid_file = pid_file_path();
    let _ = fs::write(&pid_file, format!("{}\n", std::process::id()));

    log_info(&format!(
        "node-hibernated started (pid {}, socket {})",
        std::process::id(),
        sock.display()
    ));

    let state = Arc::new(DaemonState {
        db,
        locks: OperationLocks::new(),
        started_at: Instant::now(),
        fs_activity: Mutex::new(HashMap::new()),
        watcher_dirty: AtomicBool::new(true),
    });

    // IPC acceptor thread
    let ipc_state = Arc::clone(&state);
    let ipc_thread = std::thread::spawn(move || {
        while !SHUTDOWN.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let st = Arc::clone(&ipc_state);
                    std::thread::spawn(move || handle_client(stream, &st));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => {
                    log_warn(&format!("Socket accept error: {e}"));
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    });

    let (fs_tx, fs_rx): (Sender<FsEvent>, Receiver<FsEvent>) = mpsc::channel();
    let mut watcher: Option<FsEventWatcher> = None;

    while !SHUTDOWN.load(Ordering::SeqCst) {
        if state.watcher_dirty.swap(false, Ordering::SeqCst) {
            drop(watcher.take());
            let watch_paths = collect_watch_paths(&state.db);
            if !watch_paths.is_empty() {
                watcher = FsEventWatcher::start(&watch_paths, 2.0, fs_tx.clone());
                log_info(&format!(
                    "FSEvents watching {} location(s)",
                    watch_paths.len()
                ));
            }
        }

        // Drain coalesced FSEvents
        drain_fsevents(&state, &fs_rx);

        let cfg = state.db.get_config().unwrap_or_default();
        if !cfg.daemon_paused {
            let fs_snapshot = {
                let g = state.fs_activity.lock().unwrap_or_else(|p| p.into_inner());
                g.clone()
            };
            if let Err(e) =
                evaluate_projects_tick(&state.db, &state.locks, &fs_snapshot, &cfg)
            {
                log_warn(&format!("Monitor tick error: {e}"));
            }
        }

        let sleep_secs = cfg.monitor_interval_secs.clamp(2, 60);
        for _ in 0..(sleep_secs * 5) {
            if SHUTDOWN.load(Ordering::SeqCst) || state.watcher_dirty.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    log_info("node-hibernated shutting down gracefully");
    drop(watcher.take());
    let _ = ipc_thread.join();
    let _ = fs::remove_file(&sock);
    let _ = fs::remove_file(&pid_file);
}

fn collect_watch_paths(db: &Database) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    if let Ok(roots) = db.list_watch_roots() {
        for r in roots {
            if Path::new(&r.path).exists() && !paths.contains(&r.path) {
                paths.push(r.path);
            }
        }
    }
    if let Ok(projects) = db.list_projects() {
        for p in projects {
            if Path::new(&p.canonical_path).exists()
                && !paths.iter().any(|root| {
                    p.canonical_path == *root || p.canonical_path.starts_with(&format!("{root}/"))
                })
            {
                paths.push(p.canonical_path);
            }
        }
    }
    paths
}

fn drain_fsevents(state: &DaemonState, rx: &Receiver<FsEvent>) {
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    if events.is_empty() {
        return;
    }
    let Ok(projects) = state.db.list_projects() else {
        return;
    };
    let now = now_unix();
    let mut map = state.fs_activity.lock().unwrap_or_else(|p| p.into_inner());
    for ev in events {
        for p in &projects {
            if ev.path == p.canonical_path
                || ev.path.starts_with(&format!("{}/", p.canonical_path))
            {
                map.insert(p.id, now);
            }
        }
    }
}

fn handle_client(mut stream: UnixStream, state: &DaemonState) {
    // On macOS/BSD, accepted sockets inherit O_NONBLOCK from a non-blocking listener.
    // Switch the client stream back to blocking mode so responses > 8 KB never hit WouldBlock.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }

    let resp = match serde_json::from_str::<IpcRequest>(&line) {
        Ok(req) => dispatch_request(req, state),
        Err(e) => IpcResponse::err(format!("invalid IPC request: {e}")),
    };

    if let Ok(json) = serde_json::to_string(&resp) {
        let _ = stream.write_all(json.as_bytes());
        let _ = stream.write_all(b"\n");
        let _ = stream.flush();
    }
}

fn projects_with_live_procs(db: &Database) -> nh_core::Result<Vec<nh_core::models::Project>> {
    let mut projects = db.list_projects()?;
    let active = detect_active_processes_for_projects(&projects);
    for p in &mut projects {
        if let Some(procs) = active.get(&p.id) {
            p.active_processes = procs.clone();
        }
    }
    Ok(projects)
}

fn dispatch_request(req: IpcRequest, state: &DaemonState) -> IpcResponse {
    match req {
        IpcRequest::Ping => IpcResponse::success(IpcData::Pong),
        IpcRequest::Status => {
            let cfg = state.db.get_config().unwrap_or_default();
            let overview = state.db.compute_overview().unwrap_or_default();
            let projects = projects_with_live_procs(&state.db).unwrap_or_default();
            let watch_roots = state.db.list_watch_roots().unwrap_or_default();
            IpcResponse::success(IpcData::Status(DaemonStatusPayload {
                running: true,
                pid: std::process::id(),
                uptime_secs: state.started_at.elapsed().as_secs(),
                config: cfg,
                overview,
                projects,
                watch_roots,
            }))
        }
        IpcRequest::ListProjects => {
            let overview = state.db.compute_overview().unwrap_or_default();
            match projects_with_live_procs(&state.db) {
                Ok(projects) => IpcResponse::success(IpcData::Projects { overview, projects }),
                Err(e) => IpcResponse::err(e.to_string()),
            }
        }
        IpcRequest::ScanRoot { path, trusted } => {
            match scan_and_register_root(&state.db, Path::new(&path), trusted) {
                Ok(report) => {
                    state.watcher_dirty.store(true, Ordering::SeqCst);
                    IpcResponse::success(IpcData::Scan(report))
                }
                Err(e) => IpcResponse::err(e.to_string()),
            }
        }
        IpcRequest::RegisterProject { path, trusted } => {
            match register_single_project(&state.db, Path::new(&path), trusted, true) {
                Ok(p) => {
                    state.watcher_dirty.store(true, Ordering::SeqCst);
                    IpcResponse::success(IpcData::Project(p))
                }
                Err(e) => IpcResponse::err(e.to_string()),
            }
        }
        IpcRequest::RemoveProject { project_id } => {
            match state.db.remove_project(project_id) {
                Ok(_) => {
                    state.watcher_dirty.store(true, Ordering::SeqCst);
                    IpcResponse::success(IpcData::Ok {
                        message: format!("Removed project {project_id} from manager"),
                    })
                }
                Err(e) => IpcResponse::err(e.to_string()),
            }
        }
        IpcRequest::RemoveWatchRoot { path } => match state.db.remove_watch_root(&path) {
            Ok(_) => {
                state.watcher_dirty.store(true, Ordering::SeqCst);
                IpcResponse::success(IpcData::Ok {
                    message: format!("Removed watch root {path}"),
                })
            }
            Err(e) => IpcResponse::err(e.to_string()),
        },
        IpcRequest::Hibernate { project_id, is_auto } => {
            match hibernate_project(&state.db, &state.locks, project_id, is_auto) {
                Ok(p) => IpcResponse::success(IpcData::Project(p)),
                Err(e) => IpcResponse::err(e.to_string()),
            }
        }
        IpcRequest::Wake {
            project_id,
            is_auto,
            trust,
        } => {
            let cfg = state.db.get_config().unwrap_or_default();
            match wake_project(&state.db, &state.locks, project_id, is_auto, trust, &cfg) {
                Ok(p) => IpcResponse::success(IpcData::Project(p)),
                Err(e) => IpcResponse::err(e.to_string()),
            }
        }
        IpcRequest::RefreshProject { project_id } => {
            match refresh_project_status(&state.db, project_id) {
                Ok(p) => IpcResponse::success(IpcData::Project(p)),
                Err(e) => IpcResponse::err(e.to_string()),
            }
        }
        IpcRequest::SetExclude {
            project_id,
            excluded,
        } => match state.db.get_project_by_id(project_id) {
            Ok(Some(mut p)) => {
                p.excluded_auto = excluded;
                if let Err(e) = state.db.update_project(&p) {
                    IpcResponse::err(e.to_string())
                } else {
                    IpcResponse::success(IpcData::Project(p))
                }
            }
            Ok(None) => IpcResponse::err("project not found"),
            Err(e) => IpcResponse::err(e.to_string()),
        },
        IpcRequest::SetTrusted {
            project_id,
            trusted,
        } => match state.db.get_project_by_id(project_id) {
            Ok(Some(mut p)) => {
                p.is_trusted = trusted;
                if let Err(e) = state.db.update_project(&p) {
                    IpcResponse::err(e.to_string())
                } else {
                    IpcResponse::success(IpcData::Project(p))
                }
            }
            Ok(None) => IpcResponse::err("project not found"),
            Err(e) => IpcResponse::err(e.to_string()),
        },
        IpcRequest::SetThreshold {
            project_id,
            threshold_secs,
        } => match state.db.get_project_by_id(project_id) {
            Ok(Some(mut p)) => {
                p.inactivity_threshold_secs = threshold_secs;
                if let Err(e) = state.db.update_project(&p) {
                    IpcResponse::err(e.to_string())
                } else {
                    IpcResponse::success(IpcData::Project(p))
                }
            }
            Ok(None) => IpcResponse::err("project not found"),
            Err(e) => IpcResponse::err(e.to_string()),
        },
        IpcRequest::ProtectProject {
            project_id,
            minutes,
        } => match state.db.get_project_by_id(project_id) {
            Ok(Some(mut p)) => {
                p.protected_until = if minutes > 0 {
                    Some(now_unix() + minutes * 60)
                } else {
                    None
                };
                if let Err(e) = state.db.update_project(&p) {
                    IpcResponse::err(e.to_string())
                } else {
                    IpcResponse::success(IpcData::Project(p))
                }
            }
            Ok(None) => IpcResponse::err("project not found"),
            Err(e) => IpcResponse::err(e.to_string()),
        },
        IpcRequest::GetConfig => match state.db.get_config() {
            Ok(cfg) => IpcResponse::success(IpcData::Config(cfg)),
            Err(e) => IpcResponse::err(e.to_string()),
        },
        IpcRequest::SetConfig { config } => match state.db.save_config(&config) {
            Ok(_) => IpcResponse::success(IpcData::Config(config)),
            Err(e) => IpcResponse::err(e.to_string()),
        },
        IpcRequest::ListLogs { limit } => match state.db.list_logs(limit) {
            Ok(logs) => IpcResponse::success(IpcData::Logs(logs)),
            Err(e) => IpcResponse::err(e.to_string()),
        },
        IpcRequest::CheckWakeForCwd { cwd } => {
            match state.db.find_project_for_cwd(Path::new(&cwd)) {
                Ok(proj) => IpcResponse::success(IpcData::CwdWake(CwdWakeInfo {
                    found: proj.is_some(),
                    project: proj,
                })),
                Err(e) => IpcResponse::err(e.to_string()),
            }
        }
        IpcRequest::Shutdown => {
            SHUTDOWN.store(true, Ordering::SeqCst);
            IpcResponse::success(IpcData::Ok {
                message: "Shutting down node-hibernated".into(),
            })
        }
    }
}
