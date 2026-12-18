use nh_core::config::{app_support_dir, db_path, ensure_app_dirs, home_dir, now_unix, socket_path};
use nh_core::db::Database;
use nh_core::discovery::{register_single_project, scan_and_register_root};
use nh_core::ipc::{send_request, IpcData, IpcRequest};
use nh_core::lifecycle::{
    hibernate_project, refresh_project_status, wake_project, OperationLocks,
};
use nh_core::models::{LifecycleState, Project};
use nh_core::pkg_manager::enriched_path;
use nh_core::process::detect_active_processes_for_projects;
use nh_core::storage::format_bytes;
use std::env;
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const ZSH_START_MARKER: &str = "# >>> NodeVac >>>";
const ZSH_END_MARKER: &str = "# <<< NodeVac <<<";
const LEGACY_ZSH_START_MARKER: &str = "# >>> Node Hibernate >>>";
const LEGACY_ZSH_END_MARKER: &str = "# <<< Node Hibernate <<<";
const EMBEDDED_ZSH_SCRIPT: &str = include_str!("../../../../shell/node-hibernate.zsh");

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" || args[0] == "help" {
        print_help();
        return;
    }

    let code = match run_cli(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    };
    std::process::exit(code);
}

fn print_help() {
    println!(
        "nodevac - Lightweight macOS Node.js dependency storage manager

USAGE:
  nodevac scan <dir> [--trust]        Scan directory and register Node.js projects
  nodevac register <dir> [--trust]    Register a single project manually
  nodevac unregister <project>        Remove project from manager (files untouched)
  nodevac list [--json]               List registered projects and storage usage
  nodevac status                      Show overview statistics and daemon status
  nodevac hibernate <project>         Safely remove project's node_modules
  nodevac wake <project> [--no-trust] Restore project dependencies via lockfile
  nodevac run [--trust] -- <cmd...>   Restore if hibernated, then execute command
  nodevac protect <project> [minutes] Temporarily protect from auto-hibernation (0=off)
  nodevac exclude <project> [--off]   Exclude/include project in auto-hibernation
  nodevac trust <project> [--off]     Mark project trusted for auto-restoration
  nodevac threshold <project> <secs>  Set per-project inactivity threshold (0=default)
  nodevac logs [limit]                Show recent operation logs
  nodevac config [--auto on|off] [--inactivity <secs>]
  nodevac daemon <start|stop|status>  Manage background monitoring daemon
  nodevac shell-install               Install reversible zsh shell integration
  nodevac shell-uninstall             Remove zsh shell integration
  nodevac shell-status                Check zsh shell integration status"
    );
}

fn daemon_is_running() -> bool {
    UnixStream::connect(socket_path()).is_ok()
}

fn resolve_project_id(db: &Database, query: &str) -> Result<Project, String> {
    db.find_project(query)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("project '{query}' is not registered"))
}

fn run_cli(args: &[String]) -> Result<i32, String> {
    ensure_app_dirs().map_err(|e| e.to_string())?;
    let cmd = args[0].as_str();
    let rest = &args[1..];

    match cmd {
        "scan" => cmd_scan(rest),
        "register" => cmd_register(rest),
        "unregister" | "remove" => cmd_unregister(rest),
        "list" | "ls" => cmd_list(rest),
        "status" => cmd_status(rest),
        "hibernate" => cmd_hibernate(rest),
        "wake" | "restore" => cmd_wake(rest),
        "run" => cmd_run(rest),
        "protect" => cmd_protect(rest),
        "exclude" => cmd_exclude(rest),
        "trust" => cmd_trust(rest),
        "threshold" => cmd_threshold(rest),
        "logs" => cmd_logs(rest),
        "config" => cmd_config(rest),
        "daemon" => cmd_daemon(rest),
        "shell-install" => cmd_shell_install(),
        "shell-uninstall" => cmd_shell_uninstall(),
        "shell-status" => cmd_shell_status(),
        "_hook" => cmd_hook(rest),
        other => Err(format!("unknown command '{other}'. Run --help for usage.")),
    }
}

fn cmd_scan(args: &[String]) -> Result<i32, String> {
    let mut path_arg: Option<&str> = None;
    let mut trusted = false;
    for a in args {
        if a == "--trust" {
            trusted = true;
        } else if path_arg.is_none() {
            path_arg = Some(a.as_str());
        }
    }
    let dir = path_arg.ok_or("usage: node-hibernate scan <dir> [--trust]")?;
    let abs = fs::canonicalize(dir).map_err(|e| format!("invalid path '{dir}': {e}"))?;

    let report = if daemon_is_running() {
        let resp = send_request(
            &IpcRequest::ScanRoot {
                path: abs.to_string_lossy().into_owned(),
                trusted,
            },
            30,
        )
        .map_err(|e| e.to_string())?;
        if !resp.ok {
            return Err(resp.error.unwrap_or_else(|| "scan failed".into()));
        }
        match resp.data {
            Some(IpcData::Scan(r)) => r,
            _ => return Err("unexpected daemon response".into()),
        }
    } else {
        let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
        scan_and_register_root(&db, &abs, trusted).map_err(|e| e.to_string())?
    };

    println!(
        "Scanned {}: {} new, {} updated, {} monorepo/workspace(s) excluded from auto-hibernation",
        report.scanned_root, report.discovered, report.updated, report.skipped_monorepo
    );
    for p in report.projects {
        println!(
            "  [{}] {} ({}) - {} [{}]",
            p.state,
            p.name,
            p.package_manager.display_name(),
            format_bytes(p.allocated_bytes),
            p.canonical_path
        );
    }
    Ok(0)
}

fn cmd_register(args: &[String]) -> Result<i32, String> {
    let mut path_arg: Option<&str> = None;
    let mut trusted = true; // explicit single project registration implies user intent
    for a in args {
        if a == "--untrusted" {
            trusted = false;
        } else if a == "--trust" {
            trusted = true;
        } else if path_arg.is_none() {
            path_arg = Some(a.as_str());
        }
    }
    let dir = path_arg.ok_or("usage: node-hibernate register <dir>")?;
    let abs = fs::canonicalize(dir).map_err(|e| format!("invalid path '{dir}': {e}"))?;

    let p = if daemon_is_running() {
        let resp = send_request(
            &IpcRequest::RegisterProject {
                path: abs.to_string_lossy().into_owned(),
                trusted,
            },
            15,
        )
        .map_err(|e| e.to_string())?;
        if !resp.ok {
            return Err(resp.error.unwrap_or_else(|| "register failed".into()));
        }
        match resp.data {
            Some(IpcData::Project(p)) => p,
            _ => return Err("unexpected daemon response".into()),
        }
    } else {
        let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
        register_single_project(&db, &abs, trusted, true).map_err(|e| e.to_string())?
    };

    println!(
        "Registered '{}' [{}] ({}, {})",
        p.name,
        p.state,
        p.package_manager.display_name(),
        format_bytes(p.allocated_bytes)
    );
    Ok(0)
}

fn cmd_unregister(args: &[String]) -> Result<i32, String> {
    let query = args.first().ok_or("usage: node-hibernate unregister <project>")?;
    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    let p = resolve_project_id(&db, query)?;
    if daemon_is_running() {
        let resp = send_request(&IpcRequest::RemoveProject { project_id: p.id }, 10)
            .map_err(|e| e.to_string())?;
        if !resp.ok {
            return Err(resp.error.unwrap_or_else(|| "unregister failed".into()));
        }
    } else {
        db.remove_project(p.id).map_err(|e| e.to_string())?;
    }
    println!(
        "Removed '{}' from NodeVac (project files on disk were not modified).",
        p.name
    );
    Ok(0)
}

fn cmd_list(args: &[String]) -> Result<i32, String> {
    let as_json = args.iter().any(|a| a == "--json");
    let (overview, mut projects) = if daemon_is_running() {
        let resp = send_request(&IpcRequest::ListProjects, 10).map_err(|e| e.to_string())?;
        match resp.data {
            Some(IpcData::Projects { overview, projects }) => (overview, projects),
            _ => return Err("unexpected response".into()),
        }
    } else {
        let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
        let mut projs = db.list_projects().map_err(|e| e.to_string())?;
        let active = detect_active_processes_for_projects(&projs);
        for p in &mut projs {
            if let Some(a) = active.get(&p.id) {
                p.active_processes = a.clone();
            }
        }
        let ov = db.compute_overview().map_err(|e| e.to_string())?;
        (ov, projs)
    };

    if as_json {
        let payload = serde_json::json!({
            "overview": overview,
            "projects": projects,
        });
        println!("{}", serde_json::to_string_pretty(&payload).unwrap());
        return Ok(0);
    }

    if projects.is_empty() {
        println!("No projects registered. Run `node-hibernate scan <dir>` to discover projects.");
        return Ok(0);
    }

    projects.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    println!(
        "{:<4} {:<24} {:<12} {:<12} {:<10} {:<10} {}",
        "ID", "NAME", "STATE", "PM", "ALLOCATED", "RECLAIM", "PATH"
    );
    for p in &projects {
        let mono_tag = if p.is_monorepo { " [monorepo]" } else { "" };
        println!(
            "{:<4} {:<24} {:<12} {:<12} {:<10} {:<10} {}{}",
            p.id,
            truncate(&p.name, 23),
            p.state.as_str(),
            p.package_manager.display_name(),
            format_bytes(p.allocated_bytes),
            format_bytes(p.reclaimable_bytes),
            p.path,
            mono_tag
        );
        if let Some(ref err) = p.last_error {
            println!("     ERROR: {err}");
        }
    }
    println!(
        "\nTotal: {} projects | Active: {} | Idle: {} | Hibernated: {} | Allocated: {} | Reclaimed: {}",
        overview.total_projects,
        overview.active_count,
        overview.idle_count,
        overview.hibernated_count,
        format_bytes(overview.total_allocated_bytes),
        format_bytes(overview.total_reclaimed_bytes)
    );
    Ok(0)
}

fn cmd_status(args: &[String]) -> Result<i32, String> {
    let as_json = args.iter().any(|a| a == "--json");
    if daemon_is_running() {
        let resp = send_request(&IpcRequest::Status, 10).map_err(|e| e.to_string())?;
        if let Some(IpcData::Status(st)) = resp.data {
            if as_json {
                println!("{}", serde_json::to_string_pretty(&st).unwrap());
                return Ok(0);
            }
            println!(
                "Daemon: RUNNING (pid {}, uptime {}s, auto-hibernate: {}, paused: {})",
                st.pid, st.uptime_secs, st.config.auto_hibernate_enabled, st.config.daemon_paused
            );
            println!(
                "Projects: {} total ({} active, {} idle, {} hibernated, {} unavailable, {} error)",
                st.overview.total_projects,
                st.overview.active_count,
                st.overview.idle_count,
                st.overview.hibernated_count,
                st.overview.unavailable_count,
                st.overview.error_count
            );
            println!(
                "Storage: {} allocated ({} reclaimable) | {} reclaimed by hibernation",
                format_bytes(st.overview.total_allocated_bytes),
                format_bytes(st.overview.total_reclaimable_bytes),
                format_bytes(st.overview.total_reclaimed_bytes)
            );
            return Ok(0);
        }
    }

    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    let ov = db.compute_overview().map_err(|e| e.to_string())?;
    let cfg = db.get_config().map_err(|e| e.to_string())?;
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "daemon_running": false,
                "config": cfg,
                "overview": ov
            }))
            .unwrap()
        );
        return Ok(0);
    }
    println!(
        "Daemon: STOPPED (auto-hibernate: {}, default inactivity: {}s)",
        cfg.auto_hibernate_enabled, cfg.default_inactivity_secs
    );
    println!(
        "Projects: {} total ({} active, {} idle, {} hibernated)",
        ov.total_projects, ov.active_count, ov.idle_count, ov.hibernated_count
    );
    println!(
        "Storage: {} allocated | {} reclaimed",
        format_bytes(ov.total_allocated_bytes),
        format_bytes(ov.total_reclaimed_bytes)
    );
    Ok(0)
}

fn cmd_hibernate(args: &[String]) -> Result<i32, String> {
    let query = args.first().ok_or("usage: node-hibernate hibernate <project>")?;
    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    let target = resolve_project_id(&db, query)?;

    let p = if daemon_is_running() {
        let resp = send_request(
            &IpcRequest::Hibernate {
                project_id: target.id,
                is_auto: false,
            },
            30,
        )
        .map_err(|e| e.to_string())?;
        if !resp.ok {
            return Err(resp.error.unwrap_or_else(|| "hibernate failed".into()));
        }
        match resp.data {
            Some(IpcData::Project(p)) => p,
            _ => return Err("unexpected response".into()),
        }
    } else {
        let locks = OperationLocks::new();
        hibernate_project(&db, &locks, target.id, false).map_err(|e| e.to_string())?
    };

    println!(
        "Hibernated '{}': node_modules removed (reclaimed {}).",
        p.name,
        format_bytes(p.last_reclaimed_bytes)
    );
    Ok(0)
}

fn cmd_wake(args: &[String]) -> Result<i32, String> {
    let mut query: Option<&str> = None;
    let mut trust = true;
    for a in args {
        if a == "--no-trust" {
            trust = false;
        } else if query.is_none() {
            query = Some(a.as_str());
        }
    }
    let q = query.ok_or("usage: node-hibernate wake <project>")?;
    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    let target = resolve_project_id(&db, q)?;

    let p = wake_by_id(&db, target.id, false, trust)?;
    println!(
        "Restored '{}' ({} packages, {}).",
        p.name,
        p.package_count,
        format_bytes(p.allocated_bytes)
    );
    Ok(0)
}

fn wake_by_id(
    db: &Database,
    project_id: i64,
    is_auto: bool,
    trust: bool,
) -> Result<Project, String> {
    let cfg = db.get_config().map_err(|e| e.to_string())?;
    if daemon_is_running() {
        let resp = send_request(
            &IpcRequest::Wake {
                project_id,
                is_auto,
                trust,
            },
            cfg.install_timeout_secs + 15,
        )
        .map_err(|e| e.to_string())?;
        if !resp.ok {
            return Err(resp.error.unwrap_or_else(|| "wake failed".into()));
        }
        match resp.data {
            Some(IpcData::Project(p)) => Ok(p),
            _ => Err("unexpected response".into()),
        }
    } else {
        let locks = OperationLocks::new();
        wake_project(db, &locks, project_id, is_auto, trust, &cfg).map_err(|e| e.to_string())
    }
}

fn cmd_run(args: &[String]) -> Result<i32, String> {
    let mut trust = false;
    let mut cmd_start = 0usize;
    for (idx, a) in args.iter().enumerate() {
        if a == "--trust" {
            trust = true;
            cmd_start = idx + 1;
        } else if a == "--" {
            cmd_start = idx + 1;
            break;
        } else {
            cmd_start = idx;
            break;
        }
    }
    let cmd_args = &args[cmd_start..];
    if cmd_args.is_empty() {
        return Err("usage: node-hibernate run [--trust] -- <command...>".into());
    }

    let cwd = env::current_dir().map_err(|e| e.to_string())?;
    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    if let Some(proj) = db.find_project_for_cwd(&cwd).map_err(|e| e.to_string())? {
        if proj.state == LifecycleState::Hibernated || !Path::new(&proj.canonical_path).join("node_modules").exists() {
            println!("NodeVac:");
            println!("Project '{}' is hibernated.\n", proj.name);
            println!("Restoring dependencies...");
            println!("Installing packages...\n");
            let is_auto = !trust;
            wake_by_id(&db, proj.id, is_auto, trust)?;
            println!("Dependencies restored successfully.\n");
            println!("Executing {}...\n", cmd_args.join(" "));
        }
    }

    exec_original_command(cmd_args)
}

fn cmd_hook(args: &[String]) -> Result<i32, String> {
    let mut cwd_arg: Option<String> = None;
    let mut cmd_display: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--cwd" if i + 1 < args.len() => {
                cwd_arg = Some(args[i + 1].clone());
                i += 2;
            }
            "--cmd" if i + 1 < args.len() => {
                cmd_display = Some(args[i + 1].clone());
                i += 2;
            }
            _ => i += 1,
        }
    }

    let cwd = cwd_arg
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    // Fast path: check via daemon if running, else DB directly
    let proj_opt = if daemon_is_running() {
        match send_request(
            &IpcRequest::CheckWakeForCwd {
                cwd: cwd.to_string_lossy().into_owned(),
            },
            3,
        ) {
            Ok(resp) if resp.ok => match resp.data {
                Some(IpcData::CwdWake(info)) => info.project,
                _ => None,
            },
            _ => None,
        }
    } else if db_path().exists() {
        Database::open(&db_path())
            .ok()
            .and_then(|db| db.find_project_for_cwd(&cwd).ok().flatten())
    } else {
        None
    };

    let Some(proj) = proj_opt else {
        return Ok(0);
    };

    let needs_restore = proj.state == LifecycleState::Hibernated
        || !Path::new(&proj.canonical_path).join("node_modules").exists();
    if !needs_restore {
        return Ok(0);
    }

    if proj.state == LifecycleState::Unavailable {
        eprintln!(
            "NodeVac: project '{}' volume is unavailable; cannot restore.",
            proj.name
        );
        return Ok(1);
    }

    if !proj.is_trusted {
        eprintln!(
            "NodeVac: project '{}' is hibernated but not marked trusted for automatic lifecycle scripts.",
            proj.name
        );
        eprintln!(
            "Run `nodevac wake \"{}\"` to trust and restore dependencies.",
            proj.name
        );
        return Ok(1);
    }

    eprintln!("NodeVac:");
    eprintln!("Project is hibernated.\n");
    eprintln!("Restoring dependencies...");
    eprintln!("Installing packages...\n");

    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    match wake_by_id(&db, proj.id, true, false) {
        Ok(_) => {
            eprintln!("Dependencies restored successfully.\n");
            if let Some(c) = cmd_display {
                eprintln!("Executing {c}...\n");
            }
            Ok(0)
        }
        Err(e) => {
            eprintln!("NodeVac restoration failed: {e}");
            Ok(1)
        }
    }
}

fn exec_original_command(cmd_args: &[String]) -> Result<i32, String> {
    let status = Command::new(&cmd_args[0])
        .args(&cmd_args[1..])
        .env("NODE_HIBERNATE_ACTIVE", "1")
        .env("PATH", enriched_path())
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| format!("failed to execute '{}': {e}", cmd_args[0]))?;
    Ok(status.code().unwrap_or(1))
}

fn cmd_protect(args: &[String]) -> Result<i32, String> {
    let query = args.first().ok_or("usage: node-hibernate protect <project> [minutes]")?;
    let minutes: i64 = args
        .get(1)
        .map(|s| {
            if s == "--off" || s == "off" {
                Ok(0)
            } else {
                s.parse::<i64>()
                    .map_err(|_| format!("invalid minutes '{s}'"))
            }
        })
        .transpose()?
        .unwrap_or(60);

    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    let mut p = resolve_project_id(&db, query)?;
    if daemon_is_running() {
        let resp = send_request(
            &IpcRequest::ProtectProject {
                project_id: p.id,
                minutes,
            },
            5,
        )
        .map_err(|e| e.to_string())?;
        if !resp.ok {
            return Err(resp.error.unwrap_or_else(|| "protect failed".into()));
        }
    } else {
        p.protected_until = if minutes > 0 {
            Some(now_unix() + minutes * 60)
        } else {
            None
        };
        db.update_project(&p).map_err(|e| e.to_string())?;
    }

    if minutes > 0 {
        println!("Protected '{}' from auto-hibernation for {minutes} minute(s).", p.name);
    } else {
        println!("Cleared temporary protection on '{}'.", p.name);
    }
    Ok(0)
}

fn cmd_exclude(args: &[String]) -> Result<i32, String> {
    let query = args.first().ok_or("usage: node-hibernate exclude <project> [--off]")?;
    let off = args.iter().any(|a| a == "--off");
    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    let mut p = resolve_project_id(&db, query)?;
    p.excluded_auto = !off;
    if daemon_is_running() {
        let _ = send_request(
            &IpcRequest::SetExclude {
                project_id: p.id,
                excluded: p.excluded_auto,
            },
            5,
        );
    } else {
        db.update_project(&p).map_err(|e| e.to_string())?;
    }
    println!(
        "{} '{}' {} automatic hibernation.",
        if p.excluded_auto { "Excluded" } else { "Included" },
        p.name,
        if p.excluded_auto { "from" } else { "in" }
    );
    Ok(0)
}

fn cmd_trust(args: &[String]) -> Result<i32, String> {
    let query = args.first().ok_or("usage: node-hibernate trust <project> [--off]")?;
    let off = args.iter().any(|a| a == "--off");
    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    let mut p = resolve_project_id(&db, query)?;
    p.is_trusted = !off;
    if daemon_is_running() {
        let _ = send_request(
            &IpcRequest::SetTrusted {
                project_id: p.id,
                trusted: p.is_trusted,
            },
            5,
        );
    } else {
        db.update_project(&p).map_err(|e| e.to_string())?;
    }
    println!(
        "Project '{}' trust set to {}.",
        p.name, p.is_trusted
    );
    Ok(0)
}

fn cmd_threshold(args: &[String]) -> Result<i32, String> {
    if args.len() < 2 {
        return Err("usage: node-hibernate threshold <project> <seconds>".into());
    }
    let secs: i64 = args[1]
        .parse()
        .map_err(|_| format!("invalid seconds '{}'", args[1]))?;
    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    let mut p = resolve_project_id(&db, &args[0])?;
    p.inactivity_threshold_secs = if secs <= 0 { None } else { Some(secs) };
    if daemon_is_running() {
        let _ = send_request(
            &IpcRequest::SetThreshold {
                project_id: p.id,
                threshold_secs: p.inactivity_threshold_secs,
            },
            5,
        );
    } else {
        db.update_project(&p).map_err(|e| e.to_string())?;
    }
    println!(
        "Updated inactivity threshold for '{}' to {}.",
        p.name,
        p.inactivity_threshold_secs
            .map(|s| format!("{s}s"))
            .unwrap_or_else(|| "global default".into())
    );
    Ok(0)
}

fn cmd_logs(args: &[String]) -> Result<i32, String> {
    let limit = args
        .first()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(30);
    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    let logs = db.list_logs(limit).map_err(|e| e.to_string())?;
    for l in logs {
        println!(
            "[{}] {} {} [{}] {}",
            l.created_at, l.project_name, l.operation, l.status, l.message
        );
    }
    Ok(0)
}

fn cmd_config(args: &[String]) -> Result<i32, String> {
    let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
    let mut cfg = db.get_config().map_err(|e| e.to_string())?;
    let mut changed = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--auto" if i + 1 < args.len() => {
                cfg.auto_hibernate_enabled = args[i + 1] == "on" || args[i + 1] == "true";
                changed = true;
                i += 2;
            }
            "--inactivity" if i + 1 < args.len() => {
                cfg.default_inactivity_secs = args[i + 1]
                    .parse::<i64>()
                    .map_err(|_| "invalid inactivity seconds")?;
                changed = true;
                i += 2;
            }
            "--pause" => {
                cfg.daemon_paused = true;
                changed = true;
                i += 1;
            }
            "--resume" => {
                cfg.daemon_paused = false;
                changed = true;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if changed {
        if daemon_is_running() {
            let _ = send_request(&IpcRequest::SetConfig { config: cfg.clone() }, 5);
        } else {
            db.save_config(&cfg).map_err(|e| e.to_string())?;
        }
    }
    println!("{}", serde_json::to_string_pretty(&cfg).unwrap());
    Ok(0)
}

fn cmd_daemon(args: &[String]) -> Result<i32, String> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("status");
    match sub {
        "status" => {
            if daemon_is_running() {
                return cmd_status(&[]);
            }
            println!("node-hibernated is not running.");
            Ok(1)
        }
        "stop" => {
            if !daemon_is_running() {
                println!("node-hibernated is not running.");
                return Ok(0);
            }
            let resp = send_request(&IpcRequest::Shutdown, 5).map_err(|e| e.to_string())?;
            if resp.ok {
                println!("node-hibernated stopped.");
                Ok(0)
            } else {
                Err(resp.error.unwrap_or_else(|| "shutdown failed".into()))
            }
        }
        "start" => {
            if daemon_is_running() {
                println!("node-hibernated is already running.");
                return Ok(0);
            }
            let exe = env::current_exe().map_err(|e| e.to_string())?;
            let daemon_bin = exe
                .parent()
                .map(|p| p.join("node-hibernated"))
                .filter(|p| p.exists())
                .unwrap_or_else(|| PathBuf::from("node-hibernated"));

            Command::new(&daemon_bin)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("failed to launch {}: {e}", daemon_bin.display()))?;

            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if daemon_is_running() {
                    println!("node-hibernated started.");
                    return Ok(0);
                }
            }
            Err("node-hibernated did not bind socket in time; check logs".into())
        }
        "refresh" => {
            let db = Database::open(&db_path()).map_err(|e| e.to_string())?;
            for p in db.list_projects().map_err(|e| e.to_string())? {
                let _ = refresh_project_status(&db, p.id);
            }
            Ok(0)
        }
        _ => Err("usage: node-hibernate daemon <start|stop|status>".into()),
    }
}

fn zsh_script_install_path() -> PathBuf {
    app_support_dir().join("nodevac.zsh")
}

fn zshrc_path() -> PathBuf {
    home_dir().join(".zshrc")
}

fn cmd_shell_install() -> Result<i32, String> {
    let script_path = zsh_script_install_path();
    let exe_header = env::current_exe()
        .ok()
        .map(|p| format!("export NODEVAC_INSTALLED_CLI=\"{}\"\n", p.display()))
        .unwrap_or_default();
    let script_contents = format!("{exe_header}{EMBEDDED_ZSH_SCRIPT}");
    fs::write(&script_path, script_contents).map_err(|e| e.to_string())?;

    let zshrc = zshrc_path();
    let existing = replace_marked_block_with(
        &fs::read_to_string(&zshrc).unwrap_or_default(),
        LEGACY_ZSH_START_MARKER,
        LEGACY_ZSH_END_MARKER,
        "",
    );
    let block = format!(
        "{ZSH_START_MARKER}\n[ -f \"{}\" ] && source \"{}\"\n{ZSH_END_MARKER}\n",
        script_path.display(),
        script_path.display()
    );

    if existing.contains(ZSH_START_MARKER) && existing.contains(ZSH_END_MARKER) {
        let updated = replace_marked_block_with(&existing, ZSH_START_MARKER, ZSH_END_MARKER, &block);
        fs::write(&zshrc, updated).map_err(|e| e.to_string())?;
    } else {
        let mut updated = existing;
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push('\n');
        updated.push_str(&block);
        fs::write(&zshrc, updated).map_err(|e| e.to_string())?;
    }

    println!("Installed NodeVac zsh shell integration in {}", zshrc.display());
    println!("Sourced script: {}", script_path.display());
    println!("Run `source ~/.zshrc` or open a new terminal tab to activate.");
    Ok(0)
}

fn cmd_shell_uninstall() -> Result<i32, String> {
    let zshrc = zshrc_path();
    if zshrc.exists() {
        let mut cleaned = fs::read_to_string(&zshrc).map_err(|e| e.to_string())?;
        if cleaned.contains(ZSH_START_MARKER) {
            cleaned = replace_marked_block_with(&cleaned, ZSH_START_MARKER, ZSH_END_MARKER, "");
        }
        if cleaned.contains(LEGACY_ZSH_START_MARKER) {
            cleaned = replace_marked_block_with(&cleaned, LEGACY_ZSH_START_MARKER, LEGACY_ZSH_END_MARKER, "");
        }
        fs::write(&zshrc, cleaned.trim_end().to_string() + "\n")
            .map_err(|e| e.to_string())?;
    }
    let script_path = zsh_script_install_path();
    if script_path.exists() {
        let _ = fs::remove_file(&script_path);
    }
    println!("Removed NodeVac zsh shell integration cleanly.");
    Ok(0)
}

fn cmd_shell_status() -> Result<i32, String> {
    let script_exists = zsh_script_install_path().exists();
    let zshrc_has_block = fs::read_to_string(zshrc_path())
        .map(|s| s.contains(ZSH_START_MARKER) && s.contains(ZSH_END_MARKER))
        .unwrap_or(false);
    println!(
        "Shell integration: {} (script: {}, ~/.zshrc block: {})",
        if script_exists && zshrc_has_block {
            "INSTALLED"
        } else {
            "NOT INSTALLED"
        },
        script_exists,
        zshrc_has_block
    );
    Ok(0)
}

fn replace_marked_block_with(content: &str, start_marker: &str, end_marker: &str, replacement: &str) -> String {
    let Some(start) = content.find(start_marker) else {
        return content.to_string();
    };
    let Some(end_rel) = content[start..].find(end_marker) else {
        return content.to_string();
    };
    let end = start + end_rel + end_marker.len();
    let end_with_nl = if content[end..].starts_with('\n') {
        end + 1
    } else {
        end
    };
    let mut out = String::with_capacity(content.len());
    out.push_str(&content[..start]);
    out.push_str(replacement);
    out.push_str(&content[end_with_nl..]);
    out
}

fn truncate(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
