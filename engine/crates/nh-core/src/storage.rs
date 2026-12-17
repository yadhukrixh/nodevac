use crate::models::{Project, StorageStats, VolumeInfo};
use crate::{NhError, Result};
use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_int};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[repr(C)]
struct NhVolumeInfoRaw {
    volume_id: [c_char; 64],
    mount_point: [c_char; 1024],
    fs_type: [c_char; 32],
    is_local: i32,
}

extern "C" {
    fn nh_stat_volume(path: *const c_char, out: *mut NhVolumeInfoRaw) -> c_int;
}

pub fn stat_volume(path: &Path) -> Result<VolumeInfo> {
    let c_path = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|e| NhError::InvalidInput(e.to_string()))?;
    let mut raw = NhVolumeInfoRaw {
        volume_id: [0; 64],
        mount_point: [0; 1024],
        fs_type: [0; 32],
        is_local: 0,
    };
    let rc = unsafe { nh_stat_volume(c_path.as_ptr(), &mut raw) };
    if rc != 0 {
        return Err(NhError::VolumeUnavailable(format!(
            "unable to stat volume for {}",
            path.display()
        )));
    }
    let volume_id = unsafe { CStr::from_ptr(raw.volume_id.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    let mount_point = unsafe { CStr::from_ptr(raw.mount_point.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    let fs_type = unsafe { CStr::from_ptr(raw.fs_type.as_ptr()) }
        .to_string_lossy()
        .into_owned();

    Ok(VolumeInfo {
        volume_id,
        mount_point,
        fs_type,
        is_local: raw.is_local != 0,
    })
}

pub fn is_project_volume_available(project: &Project) -> bool {
    let p = Path::new(&project.canonical_path);
    if !p.exists() {
        return false;
    }
    match stat_volume(p) {
        Ok(vol) => vol.volume_id == project.volume_id,
        Err(_) => false,
    }
}

pub fn measure_node_modules(project_dir: &Path) -> Result<StorageStats> {
    let nm_path = project_dir.join("node_modules");
    let meta = match fs::symlink_metadata(&nm_path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StorageStats::default());
        }
        Err(e) => return Err(e.into()),
    };

    if meta.file_type().is_symlink() {
        return Ok(StorageStats {
            node_modules_exists: true,
            node_modules_is_symlink: true,
            has_symlinks: true,
            ..Default::default()
        });
    }

    if !meta.is_dir() {
        return Ok(StorageStats {
            node_modules_exists: true,
            logical_bytes: meta.len(),
            allocated_bytes: meta.blocks().saturating_mul(512),
            reclaimable_bytes: if meta.nlink() == 1 {
                meta.blocks().saturating_mul(512)
            } else {
                0
            },
            ..Default::default()
        });
    }

    let mut stats = StorageStats {
        node_modules_exists: true,
        package_count: count_packages(&nm_path),
        ..Default::default()
    };

    let mut seen_inodes: HashSet<(u64, u64)> = HashSet::new();
    let mut stack = vec![nm_path];

    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry_res in entries {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            let path = entry.path();
            let md = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let ft = md.file_type();
            if ft.is_symlink() {
                stats.has_symlinks = true;
                stats.logical_bytes = stats.logical_bytes.saturating_add(md.len());
                continue;
            }
            if ft.is_dir() {
                stack.push(path);
                continue;
            }

            // Regular file (or other non-dir, non-symlink)
            stats.logical_bytes = stats.logical_bytes.saturating_add(md.len());
            let key = (md.dev(), md.ino());
            if md.nlink() > 1 {
                stats.has_hardlinks = true;
            }
            if seen_inodes.insert(key) {
                let alloc = md.blocks().saturating_mul(512);
                stats.allocated_bytes = stats.allocated_bytes.saturating_add(alloc);
                if md.nlink() == 1 {
                    stats.reclaimable_bytes = stats.reclaimable_bytes.saturating_add(alloc);
                }
            }
        }
    }

    Ok(stats)
}

fn count_packages(nm_dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(nm_dir) else {
        return 0;
    };
    let mut count: u64 = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        let Ok(md) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if name_str.starts_with('@') && md.is_dir() {
            if let Ok(scoped) = fs::read_dir(entry.path()) {
                for sub in scoped.flatten() {
                    let sub_name = sub.file_name();
                    if !sub_name.to_string_lossy().starts_with('.') {
                        count += 1;
                    }
                }
            }
        } else if md.is_dir() || md.file_type().is_symlink() {
            count += 1;
        }
    }
    count
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
