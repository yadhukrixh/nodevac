use crate::models::Project;
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};
use std::path::Path;

#[repr(C)]
struct NhProcRecordRaw {
    pid: i32,
    ppid: i32,
    comm: [c_char; 64],
    exe_path: [c_char; 1024],
    cwd: [c_char; 1024],
    args: [c_char; 2048],
    args_len: i32,
}

extern "C" {
    fn nh_list_user_processes(out_records: *mut *mut NhProcRecordRaw, out_count: *mut c_int) -> c_int;
    fn nh_free_processes(records: *mut NhProcRecordRaw);
    fn nh_proc_has_open_path(pid: i32, prefix: *const c_char) -> c_int;
}

#[derive(Debug, Clone)]
pub struct ProcessInfo {
    pub pid: i32,
    pub ppid: i32,
    pub comm: String,
    pub exe_path: String,
    pub cwd: String,
    pub args: Vec<String>,
}

const PROTECTED_TOOLS: &[&str] = &[
    "node",
    "npm",
    "pnpm",
    "yarn",
    "npx",
    "pnpx",
    "vite",
    "next",
    "next-server",
    "webpack",
    "tsc",
    "jest",
    "vitest",
    "eslint",
    "prettier",
    "nodemon",
    "tsx",
    "ts-node",
    "esbuild",
    "rollup",
    "parcel",
    "turbo",
    "astro",
    "nuxt",
    "remix",
    "react-scripts",
    "storybook",
    "mocha",
    "tsup",
    "swc",
    "node-hibernate",
];

const IGNORED_HOST_APPS: &[&str] = &[
    "Code",
    "Code Helper",
    "Cursor",
    "Cursor Helper",
    "Electron",
    "Antigravity",
    "Finder",
    "Terminal",
    "iTerm2",
    "zsh",
    "bash",
    "fish",
    "sh",
];

pub fn list_user_processes() -> Vec<ProcessInfo> {
    let mut ptr: *mut NhProcRecordRaw = std::ptr::null_mut();
    let mut count: c_int = 0;
    let rc = unsafe { nh_list_user_processes(&mut ptr, &mut count) };
    if rc != 0 || ptr.is_null() || count <= 0 {
        if !ptr.is_null() {
            unsafe { nh_free_processes(ptr) };
        }
        return Vec::new();
    }

    let slice = unsafe { std::slice::from_raw_parts(ptr, count as usize) };
    let mut out = Vec::with_capacity(slice.len());
    for raw in slice {
        let comm = cstr_from_buf(&raw.comm);
        let exe_path = cstr_from_buf(&raw.exe_path);
        let cwd = cstr_from_buf(&raw.cwd);
        let args_str = cstr_from_buf(&raw.args);
        let args: Vec<String> = if args_str.is_empty() {
            Vec::new()
        } else {
            args_str.split('\x1f').map(|s| s.to_string()).collect()
        };
        out.push(ProcessInfo {
            pid: raw.pid,
            ppid: raw.ppid,
            comm,
            exe_path,
            cwd,
            args,
        });
    }
    unsafe { nh_free_processes(ptr) };
    out
}

fn cstr_from_buf(buf: &[c_char]) -> String {
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

pub fn is_protected_process(proc_info: &ProcessInfo) -> bool {
    let exe_name = Path::new(&proc_info.exe_path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    if IGNORED_HOST_APPS
        .iter()
        .any(|h| proc_info.comm.eq_ignore_ascii_case(h) || exe_name.eq_ignore_ascii_case(h))
    {
        return false;
    }

    // Never classify VS Code / IDE internal bundled electron helpers as project dev servers
    if proc_info.exe_path.contains(".app/Contents/")
        && !proc_info.exe_path.contains("node_modules")
    {
        return false;
    }

    if PROTECTED_TOOLS.iter().any(|t| {
        proc_info.comm.eq_ignore_ascii_case(t) || exe_name.eq_ignore_ascii_case(t)
    }) {
        return true;
    }

    if proc_info.exe_path.contains("/node_modules/") {
        return true;
    }

    // Check argv[0] or argv[1] for node scripts invoking protected tools
    for arg in proc_info.args.iter().take(3) {
        let base = Path::new(arg)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if PROTECTED_TOOLS.iter().any(|t| base.eq_ignore_ascii_case(t)) {
            return true;
        }
        if arg.contains("/node_modules/.bin/") {
            return true;
        }
    }

    false
}

fn path_matches_prefix(candidate: &str, prefix: &str) -> bool {
    if candidate.is_empty() || prefix.is_empty() {
        return false;
    }
    let trimmed = prefix.trim_end_matches('/');
    if !candidate.starts_with(trimmed) {
        return false;
    }
    let rest = &candidate[trimmed.len()..];
    rest.is_empty() || rest.starts_with('/')
}

/// Returns map of project_id -> list of human-readable active process descriptions.
pub fn detect_active_processes_for_projects(projects: &[Project]) -> HashMap<i64, Vec<String>> {
    let mut result: HashMap<i64, Vec<String>> = HashMap::new();
    if projects.is_empty() {
        return result;
    }

    let self_pid = std::process::id() as i32;
    let procs = list_user_processes();
    let by_pid: HashMap<i32, &ProcessInfo> = procs.iter().map(|p| (p.pid, p)).collect();

    // Sort projects deepest canonical path first so nested paths match most specific project
    let mut sorted_projects: Vec<&Project> = projects.iter().collect();
    sorted_projects.sort_by(|a, b| b.canonical_path.len().cmp(&a.canonical_path.len()));

    let mut matched_pids_per_project: HashMap<i64, HashSet<i32>> = HashMap::new();

    for pinfo in &procs {
        if pinfo.pid == self_pid || !is_protected_process(pinfo) {
            continue;
        }

        let mut matched_project_id: Option<i64> = None;

        // 1. Executable directly inside project/node_modules
        for proj in &sorted_projects {
            let nm_canon = format!("{}/node_modules", proj.canonical_path.trim_end_matches('/'));
            let nm_orig = format!("{}/node_modules", proj.path.trim_end_matches('/'));
            if path_matches_prefix(&pinfo.exe_path, &nm_canon)
                || path_matches_prefix(&pinfo.exe_path, &nm_orig)
            {
                matched_project_id = Some(proj.id);
                break;
            }
        }

        // 2. Process CWD inside project path (check raw + canonicalized CWD for symlinked dirs)
        if matched_project_id.is_none() {
            let cwd_canon = if pinfo.cwd.is_empty() {
                String::new()
            } else {
                std::fs::canonicalize(&pinfo.cwd)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| pinfo.cwd.clone())
            };
            for proj in &sorted_projects {
                if path_matches_prefix(&cwd_canon, &proj.canonical_path)
                    || path_matches_prefix(&pinfo.cwd, &proj.canonical_path)
                    || path_matches_prefix(&pinfo.cwd, &proj.path)
                {
                    matched_project_id = Some(proj.id);
                    break;
                }
            }
        }

        // 3. Process arguments reference project path (check raw + canonicalized path args)
        if matched_project_id.is_none() {
            let arg_canons: Vec<String> = pinfo
                .args
                .iter()
                .map(|arg| {
                    if arg.starts_with('/') {
                        std::fs::canonicalize(arg)
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_else(|_| arg.clone())
                    } else {
                        arg.clone()
                    }
                })
                .collect();

            for proj in &sorted_projects {
                if pinfo.args.iter().zip(arg_canons.iter()).any(|(raw, canon)| {
                    path_matches_prefix(canon, &proj.canonical_path)
                        || path_matches_prefix(raw, &proj.canonical_path)
                        || path_matches_prefix(raw, &proj.path)
                        || canon.contains(&format!("{}/", proj.canonical_path))
                        || raw.contains(&format!("{}/", proj.path))
                }) {
                    matched_project_id = Some(proj.id);
                    break;
                }
            }
        }

        // 4. Open file descriptors inside project's node_modules
        if matched_project_id.is_none() {
            for proj in &sorted_projects {
                if !proj.node_modules_exists {
                    continue;
                }
                let nm = format!("{}/node_modules", proj.canonical_path.trim_end_matches('/'));
                if let Ok(c_nm) = CString::new(nm) {
                    let has_fd = unsafe { nh_proc_has_open_path(pinfo.pid, c_nm.as_ptr()) };
                    if has_fd == 1 {
                        matched_project_id = Some(proj.id);
                        break;
                    }
                }
            }
        }

        if let Some(pid_proj) = matched_project_id {
            matched_pids_per_project
                .entry(pid_proj)
                .or_default()
                .insert(pinfo.pid);

            // Walk immediate protected ancestors (e.g. `npm run dev` spawning `vite`)
            let mut cur_ppid = pinfo.ppid;
            for _ in 0..4 {
                if let Some(parent) = by_pid.get(&cur_ppid) {
                    if parent.pid != self_pid && is_protected_process(parent) {
                        matched_pids_per_project
                            .entry(pid_proj)
                            .or_default()
                            .insert(parent.pid);
                        cur_ppid = parent.ppid;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
    }

    for (proj_id, pids) in matched_pids_per_project {
        let mut labels: Vec<String> = pids
            .into_iter()
            .filter_map(|pid| {
                by_pid.get(&pid).map(|info| {
                    let cmd_preview = if info.args.is_empty() {
                        info.comm.clone()
                    } else {
                        info.args
                            .iter()
                            .take(3)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    let truncated: String = cmd_preview.chars().take(60).collect();
                    format!("pid {} ({})", info.pid, truncated)
                })
            })
            .collect();
        labels.sort();
        result.insert(proj_id, labels);
    }

    result
}
