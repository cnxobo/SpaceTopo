use spacetopo_core::VolumeMetrics;

#[derive(Debug, Clone)]
pub struct VolumeInfo {
    /// Short badge text shown on the volume card (e.g. "/" or "USB").
    pub id: String,
    pub root_path: String,
    pub label: String,
    pub filesystem: String,
    /// True for APFS / local fast volumes.
    pub supports_fast_scan: bool,
    pub metrics: VolumeMetrics,
}

#[cfg(target_os = "macos")]
pub fn list_volumes() -> Vec<VolumeInfo> {
    use std::ffi::CStr;

    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count <= 0 {
        return fallback_root_volume();
    }

    let mut stats: Vec<libc::statfs> = vec![unsafe { std::mem::zeroed() }; count as usize];
    let buf_size = (stats.len() * std::mem::size_of::<libc::statfs>()) as libc::c_int;
    let actual = unsafe { libc::getfsstat(stats.as_mut_ptr(), buf_size, libc::MNT_NOWAIT) };
    if actual <= 0 {
        return fallback_root_volume();
    }
    stats.truncate(actual as usize);

    // On macOS Catalina+, "/" is the read-only Sealed System Volume; actual user capacity lives on "/System/Volumes/Data".
    let data_vol_metrics = query_volume_metrics("/System/Volumes/Data");

    let mut out = Vec::new();
    for st in &stats {
        let mount = unsafe { CStr::from_ptr(st.f_mntonname.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let fstype = unsafe { CStr::from_ptr(st.f_fstypename.as_ptr()) }
            .to_string_lossy()
            .into_owned();

        // Keep "/" and user-mounted "/Volumes/*" (skip internal APFS helper mounts & virtual filesystems)
        let is_root = mount == "/";
        let is_user_vol = mount.starts_with("/Volumes/") && !mount.contains(".timemachine");
        if !is_root && !is_user_vol {
            continue;
        }
        if matches!(
            fstype.as_str(),
            "devfs" | "autofs" | "nullfs" | "lifs" | "mtmfs"
        ) {
            continue;
        }

        let metrics = if is_root {
            data_vol_metrics.unwrap_or_else(|| statfs_to_metrics(st))
        } else {
            statfs_to_metrics(st)
        };
        if metrics.total_bytes == 0 {
            continue;
        }

        let label = if is_root {
            "Macintosh HD".to_string()
        } else {
            mount
                .trim_start_matches("/Volumes/")
                .to_string()
        };
        let badge = if is_root {
            "HD".to_string()
        } else {
            label
                .chars()
                .take(2)
                .collect::<String>()
                .to_ascii_uppercase()
        };

        out.push(VolumeInfo {
            id: badge,
            root_path: mount,
            label,
            filesystem: fstype.to_ascii_uppercase(),
            supports_fast_scan: true,
            metrics,
        });
    }

    if out.is_empty() {
        return fallback_root_volume();
    }
    out
}

#[cfg(target_os = "macos")]
fn statfs_to_metrics(st: &libc::statfs) -> VolumeMetrics {
    let bsize = st.f_bsize as u64;
    let total = st.f_blocks.saturating_mul(bsize);
    let free = st.f_bavail.saturating_mul(bsize);
    VolumeMetrics {
        total_bytes: total,
        free_bytes: free,
        used_bytes: total.saturating_sub(free),
    }
}

#[cfg(target_os = "macos")]
pub fn query_volume_metrics(path: &str) -> Option<VolumeMetrics> {
    use std::ffi::CString;
    let c_path = CString::new(path).ok()?;
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(c_path.as_ptr(), &mut st) };
    if rc != 0 {
        return None;
    }
    Some(statfs_to_metrics(&st))
}

#[cfg(target_os = "macos")]
fn fallback_root_volume() -> Vec<VolumeInfo> {
    let metrics = query_volume_metrics("/System/Volumes/Data")
        .or_else(|| query_volume_metrics("/"))
        .unwrap_or_default();
    vec![VolumeInfo {
        id: "HD".into(),
        root_path: "/".into(),
        label: "Macintosh HD".into(),
        filesystem: "APFS".into(),
        supports_fast_scan: true,
        metrics,
    }]
}

#[cfg(not(target_os = "macos"))]
pub fn list_volumes() -> Vec<VolumeInfo> {
    Vec::new()
}

#[cfg(not(target_os = "macos"))]
pub fn query_volume_metrics(_path: &str) -> Option<VolumeMetrics> {
    None
}
