use std::sync::Arc;

use spacetopo_core::{DiskTree, ScanProgress, VolumeMetrics};
use thiserror::Error;

#[derive(Debug, Clone)]
pub struct VolumeInfo {
    /// Short badge label (e.g. "C:" on Windows, "HD" / "USB" on macOS).
    pub id: String,
    pub root_path: String,
    pub label: String,
    pub filesystem: String,
    /// True if the volume supports the platform's fast scan engine (NTFS $MFT or APFS getattrlistbulk).
    pub supports_fast_scan: bool,
    pub metrics: VolumeMetrics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanPreference {
    Auto,
    ForceFast,
    ForceWalk,
}

#[derive(Debug, Error)]
pub enum ScanError {
    #[error("Elevated access is required for fast volume scan")]
    ElevationRequired,

    #[error("Scan cancelled by user")]
    Cancelled,

    #[error("{0}")]
    Message(String),
}

pub fn is_macos() -> bool {
    cfg!(target_os = "macos")
}

pub fn file_manager_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "访达"
    } else {
        "资源管理器"
    }
}

pub fn trash_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "废纸篓"
    } else {
        "回收站"
    }
}

#[cfg(windows)]
mod imp {
    use super::*;

    fn map_pref(p: ScanPreference) -> spacetopo_win::ScanPreference {
        match p {
            ScanPreference::Auto => spacetopo_win::ScanPreference::Auto,
            ScanPreference::ForceFast => spacetopo_win::ScanPreference::ForceMft,
            ScanPreference::ForceWalk => spacetopo_win::ScanPreference::ForceWalk,
        }
    }

    fn map_err(e: spacetopo_win::ScanError) -> ScanError {
        match e {
            spacetopo_win::ScanError::ElevationRequired => ScanError::ElevationRequired,
            spacetopo_win::ScanError::Cancelled => ScanError::Cancelled,
            other => ScanError::Message(other.to_string()),
        }
    }

    pub fn list_volumes() -> Vec<VolumeInfo> {
        spacetopo_win::list_volumes()
            .into_iter()
            .map(|v| VolumeInfo {
                id: format!("{}:", v.letter),
                root_path: v.root_path,
                label: v.label,
                filesystem: v.filesystem,
                supports_fast_scan: v.is_ntfs,
                metrics: v.metrics,
            })
            .collect()
    }

    pub fn scan_path(target: &str, pref: ScanPreference) -> Result<DiskTree, ScanError> {
        spacetopo_win::scan_path(target, map_pref(pref)).map_err(map_err)
    }

    pub fn scan_multiple_with_progress(
        targets: &[String],
        pref: ScanPreference,
        progress: Option<Arc<ScanProgress>>,
    ) -> Result<Vec<(String, DiskTree)>, ScanError> {
        spacetopo_win::scan_multiple_with_progress(targets, map_pref(pref), progress)
            .map_err(map_err)
    }

    pub fn has_elevated_access() -> bool {
        spacetopo_win::is_elevated()
    }

    pub fn request_elevated_access(auto_scan_arg: Option<&str>) -> bool {
        spacetopo_win::relaunch_elevated(auto_scan_arg)
    }

    pub fn reveal_in_file_manager(path: &str) {
        spacetopo_win::reveal_in_explorer(path);
    }

    pub fn move_to_trash(paths: &[String]) -> Result<(), String> {
        spacetopo_win::move_to_recycle_bin(paths)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;

    fn map_pref(p: ScanPreference) -> spacetopo_mac::ScanPreference {
        match p {
            ScanPreference::Auto => spacetopo_mac::ScanPreference::Auto,
            ScanPreference::ForceFast => spacetopo_mac::ScanPreference::ForceFast,
            ScanPreference::ForceWalk => spacetopo_mac::ScanPreference::ForceWalk,
        }
    }

    fn map_err(e: spacetopo_mac::ScanError) -> ScanError {
        match e {
            spacetopo_mac::ScanError::ElevationRequired => ScanError::ElevationRequired,
            spacetopo_mac::ScanError::Cancelled => ScanError::Cancelled,
            other => ScanError::Message(other.to_string()),
        }
    }

    pub fn list_volumes() -> Vec<VolumeInfo> {
        spacetopo_mac::list_volumes()
            .into_iter()
            .map(|v| VolumeInfo {
                id: v.id,
                root_path: v.root_path,
                label: v.label,
                filesystem: v.filesystem,
                supports_fast_scan: v.supports_fast_scan,
                metrics: v.metrics,
            })
            .collect()
    }

    pub fn scan_path(target: &str, pref: ScanPreference) -> Result<DiskTree, ScanError> {
        spacetopo_mac::scan_path(target, map_pref(pref)).map_err(map_err)
    }

    pub fn scan_multiple_with_progress(
        targets: &[String],
        pref: ScanPreference,
        progress: Option<Arc<ScanProgress>>,
    ) -> Result<Vec<(String, DiskTree)>, ScanError> {
        spacetopo_mac::scan_multiple_with_progress(targets, map_pref(pref), progress)
            .map_err(map_err)
    }

    pub fn has_elevated_access() -> bool {
        spacetopo_mac::has_full_disk_access()
    }

    pub fn request_elevated_access(_auto_scan_arg: Option<&str>) -> bool {
        spacetopo_mac::open_full_disk_access_settings()
    }

    pub fn reveal_in_file_manager(path: &str) {
        spacetopo_mac::reveal_in_finder(path);
    }

    pub fn move_to_trash(paths: &[String]) -> Result<(), String> {
        spacetopo_mac::move_to_trash(paths)
    }
}

pub use imp::{
    has_elevated_access, list_volumes, move_to_trash, request_elevated_access,
    reveal_in_file_manager, scan_multiple_with_progress, scan_path,
};
