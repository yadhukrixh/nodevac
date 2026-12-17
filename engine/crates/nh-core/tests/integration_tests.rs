use nh_core::config::now_unix;
use nh_core::db::Database;
use nh_core::discovery::{register_single_project, scan_and_register_root};
use nh_core::lifecycle::{
    evaluate_projects_tick, hibernate_project, recover_incomplete_operations, wake_project,
    OperationLocks,
};
use nh_core::models::{AppConfig, LifecycleState, LockfileType, PackageManager};
use nh_core::pkg_manager::inspect_project_manifest;
use nh_core::storage::measure_node_modules;
use nh_core::NhError;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Barrier};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "nh-test-{}-{}-{}",
            name,
            std::process::id(),
            now_unix()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create_node_project(dir: &Path, name: &str, lockfile: &str, with_node_modules: bool) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/index.js"), "console.log('hello');\n").unwrap();
    fs::write(
        dir.join("package.json"),
        format!(r#"{{"name":"{name}","version":"1.0.0"}}"#),
    )
    .unwrap();
    if !lockfile.is_empty() {
        fs::write(dir.join(lockfile), "{}\n").unwrap();
    }
    if with_node_modules {
        let pkg_dir = dir.join("node_modules/demo-pkg");
        fs::create_dir_all(&pkg_dir).unwrap();
        fs::write(pkg_dir.join("index.js"), vec![b'a'; 16384]).unwrap();
    }
}

#[test]
fn test_discovery_and_monorepo_exclusion() {
    let tmp = TempDir::new("discovery");
    create_node_project(&tmp.path().join("app-npm"), "app-npm", "package-lock.json", true);
    create_node_project(&tmp.path().join("app-pnpm"), "app-pnpm", "pnpm-lock.yaml", true);

    let mono = tmp.path().join("mono-repo");
    fs::create_dir_all(mono.join("packages/web")).unwrap();
    fs::write(
        mono.join("package.json"),
        r#"{"name":"mono-root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(mono.join("package-lock.json"), "{}").unwrap();
    create_node_project(&mono.join("packages/web"), "mono-web", "", false);

    let db = Database::open_in_memory().unwrap();
    let report = scan_and_register_root(&db, tmp.path(), false).unwrap();

    assert_eq!(report.discovered, 4);
    assert_eq!(report.skipped_monorepo, 2);

    let web = db.find_project("mono-web").unwrap().unwrap();
    assert!(web.is_monorepo);
    assert!(web.excluded_auto);

    let npm_app = db.find_project("app-npm").unwrap().unwrap();
    assert_eq!(npm_app.package_manager, PackageManager::Npm);
    assert_eq!(npm_app.lockfile_type, LockfileType::PackageLock);
    assert!(!npm_app.is_monorepo);
}

#[test]
fn test_conflicting_lockfiles_detected() {
    let tmp = TempDir::new("conflict");
    let proj = tmp.path().join("ambig");
    create_node_project(&proj, "ambig", "package-lock.json", true);
    fs::write(proj.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();

    let det = inspect_project_manifest(&proj).unwrap();
    assert_eq!(det.lockfile_type, LockfileType::Multiple);
    assert_eq!(det.package_manager, PackageManager::Ambiguous);

    let db = Database::open_in_memory().unwrap();
    let saved = register_single_project(&db, &proj, true, false).unwrap();
    assert_eq!(saved.state, LifecycleState::Error);
    assert!(saved.excluded_auto);
}

#[test]
fn test_storage_symlinks_and_hardlinks() {
    let tmp = TempDir::new("storage");
    let proj = tmp.path().join("proj");
    create_node_project(&proj, "proj", "package-lock.json", false);

    let outside = tmp.path().join("outside-secret");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("big.bin"), vec![b'x'; 200_000]).unwrap();

    let nm = proj.join("node_modules");
    fs::create_dir_all(nm.join("real-pkg")).unwrap();
    fs::write(nm.join("real-pkg/file.bin"), vec![b'y'; 32_768]).unwrap();

    // Symlink inside node_modules pointing outside must NOT count outside bytes
    symlink(&outside, nm.join("linked-pkg")).unwrap();

    // Hardlink to an external store file (nlink == 2) should appear in allocated_bytes but NOT reclaimable_bytes
    let store_file = tmp.path().join("store-blob.bin");
    fs::write(&store_file, vec![b'z'; 65_536]).unwrap();
    fs::create_dir_all(nm.join("hardlinked-pkg")).unwrap();
    fs::hard_link(&store_file, nm.join("hardlinked-pkg/blob.bin")).unwrap();

    let stats = measure_node_modules(&proj).unwrap();
    assert!(stats.node_modules_exists);
    assert!(!stats.node_modules_is_symlink);
    assert!(stats.has_symlinks);
    assert!(stats.has_hardlinks);
    assert_eq!(stats.package_count, 3);
    assert!(stats.allocated_bytes > stats.reclaimable_bytes);
    assert!(stats.logical_bytes < 150_000); // did NOT traverse outside-secret (200KB)
}

#[test]
fn test_safe_hibernation_preserves_files_and_refuses_symlink_nm() {
    let tmp = TempDir::new("hibernate");
    let proj = tmp.path().join("safe-app");
    create_node_project(&proj, "safe-app", "package-lock.json", true);

    let db = Database::open_in_memory().unwrap();
    let saved = register_single_project(&db, &proj, true, false).unwrap();
    let locks = OperationLocks::new();

    let hib = hibernate_project(&db, &locks, saved.id, false).unwrap();
    assert_eq!(hib.state, LifecycleState::Hibernated);
    assert!(!proj.join("node_modules").exists());
    assert!(proj.join("package.json").is_file());
    assert!(proj.join("package-lock.json").is_file());
    assert!(proj.join("src/index.js").is_file());

    // Now test symlinked node_modules refusal
    let target = tmp.path().join("external-nm");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("keep.txt"), "do not delete").unwrap();
    symlink(&target, proj.join("node_modules")).unwrap();

    let res = hibernate_project(&db, &locks, saved.id, false);
    assert!(matches!(res, Err(NhError::SafetyViolation(_))));
    assert!(target.join("keep.txt").is_file());
}

#[test]
fn test_concurrent_operations_blocked_by_lock() {
    let tmp = TempDir::new("concurrent");
    let proj = tmp.path().join("conc-app");
    create_node_project(&proj, "conc-app", "package-lock.json", true);

    let db = Arc::new(Database::open_in_memory().unwrap());
    let saved = register_single_project(&db, &proj, true, false).unwrap();
    let locks = Arc::new(OperationLocks::new());

    // Hold the project lock manually on main thread and ensure concurrent hibernate/wake fails with OperationInProgress
    let lock = locks.get_lock(saved.id);
    let _held = lock.lock().unwrap();

    let db2 = Arc::clone(&db);
    let locks2 = Arc::clone(&locks);
    let barrier = Arc::new(Barrier::new(2));
    let b2 = Arc::clone(&barrier);

    let handle = std::thread::spawn(move || {
        b2.wait();
        let res = hibernate_project(&db2, &locks2, saved.id, false);
        assert!(matches!(res, Err(NhError::OperationInProgress(_))));
        let cfg = AppConfig::default();
        let res2 = wake_project(&db2, &locks2, saved.id, false, true, &cfg);
        assert!(matches!(res2, Err(NhError::OperationInProgress(_))));
    });

    barrier.wait();
    handle.join().unwrap();
}

#[test]
fn test_crash_recovery_reconciles_interrupted_states() {
    let tmp = TempDir::new("recovery");
    let proj1 = tmp.path().join("p1");
    let proj2 = tmp.path().join("p2");
    create_node_project(&proj1, "p1", "package-lock.json", false);
    create_node_project(&proj2, "p2", "package-lock.json", true);

    let db = Database::open_in_memory().unwrap();
    let mut s1 = register_single_project(&db, &proj1, true, false).unwrap();
    let mut s2 = register_single_project(&db, &proj2, true, false).unwrap();

    s1.state = LifecycleState::Hibernating;
    s2.state = LifecycleState::Restoring;
    db.update_project(&s1).unwrap();
    db.update_project(&s2).unwrap();

    let count = recover_incomplete_operations(&db).unwrap();
    assert_eq!(count, 2);

    let r1 = db.get_project_by_id(s1.id).unwrap().unwrap();
    let r2 = db.get_project_by_id(s2.id).unwrap().unwrap();
    assert_eq!(r1.state, LifecycleState::Hibernated);
    assert_eq!(r2.state, LifecycleState::Error);
}

#[test]
fn test_active_process_blocks_auto_hibernation() {
    let tmp = TempDir::new("active-proc");
    let proj_a = tmp.path().join("proj-a");
    let proj_b = tmp.path().join("proj-b");
    create_node_project(&proj_a, "proj-a", "package-lock.json", true);
    create_node_project(&proj_b, "proj-b", "package-lock.json", true);
    fs::write(proj_b.join("server.js"), "setInterval(() => {}, 1000);\n").unwrap();

    let db = Database::open_in_memory().unwrap();
    let mut pa = register_single_project(&db, &proj_a, true, false).unwrap();
    let mut pb = register_single_project(&db, &proj_b, true, false).unwrap();

    // Make both appear old enough to hibernate
    let old_ts = now_unix() - 600;
    pa.last_activity_at = old_ts;
    pb.last_activity_at = old_ts;
    db.update_project(&pa).unwrap();
    db.update_project(&pb).unwrap();

    // Start a real `node` process inside proj_b if node is installed
    let node_bin = nh_core::pkg_manager::resolve_binary("node");
    let mut child_opt = node_bin.map(|bin| {
        Command::new(bin)
            .arg("server.js")
            .current_dir(&proj_b)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    });
    if child_opt.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    let locks = OperationLocks::new();
    let cfg = AppConfig {
        auto_hibernate_enabled: true,
        default_inactivity_secs: 60,
        ..Default::default()
    };
    let fs_act = HashMap::new();
    let _ = evaluate_projects_tick(&db, &locks, &fs_act, &cfg).unwrap();

    if let Some(ref mut c) = child_opt {
        let _ = c.kill();
        let _ = c.wait();
    }

    let after_a = db.get_project_by_id(pa.id).unwrap().unwrap();
    assert_eq!(after_a.state, LifecycleState::Hibernated);
    assert!(!proj_a.join("node_modules").exists());

    if child_opt.is_some() {
        let after_b = db.get_project_by_id(pb.id).unwrap().unwrap();
        assert_eq!(after_b.state, LifecycleState::Active);
        assert!(proj_b.join("node_modules").exists());
    }
}

#[test]
fn test_volume_unavailability_prevents_deletion() {
    let tmp = TempDir::new("volume");
    let proj = tmp.path().join("ext-proj");
    create_node_project(&proj, "ext-proj", "package-lock.json", true);

    let db = Database::open_in_memory().unwrap();
    let mut saved = register_single_project(&db, &proj, true, false).unwrap();
    // Simulate volume UUID mismatch (disconnected external SSD)
    saved.volume_id = "00000000-DEAD-BEEF-0000-000000000000".into();
    db.update_project(&saved).unwrap();

    let locks = OperationLocks::new();
    let res = hibernate_project(&db, &locks, saved.id, false);
    assert!(matches!(res, Err(NhError::VolumeUnavailable(_))));

    let reloaded = db.get_project_by_id(saved.id).unwrap().unwrap();
    assert_eq!(reloaded.state, LifecycleState::Unavailable);
    assert!(proj.join("node_modules").exists());
}
