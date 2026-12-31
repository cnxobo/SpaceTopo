pub mod apfs_bulk;
pub mod error;
pub mod shell;
pub mod volumes;

use std::path::Path;
use std::sync::Arc;

use spacetopo_core::{DiskTree, ScanProgress};

pub use error::ScanError;
pub use shell::{
    has_full_disk_access, move_to_trash, open_full_disk_access_settings, reveal_in_finder,
};
pub use volumes::{VolumeInfo, list_volumes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanPreference {
    Auto,
    ForceFast,
    ForceWalk,
}

pub fn scan_path(target: &str, pref: ScanPreference) -> Result<DiskTree, ScanError> {
    scan_path_with_progress(target, pref, None)
}

pub fn scan_path_with_progress(
    target: &str,
    _pref: ScanPreference,
    progress: Option<Arc<ScanProgress>>,
) -> Result<DiskTree, ScanError> {
    apfs_bulk::scan_directory_with_progress(Path::new(target), progress)
}

pub fn scan_multiple_with_progress(
    targets: &[String],
    pref: ScanPreference,
    progress: Option<Arc<ScanProgress>>,
) -> Result<Vec<(String, DiskTree)>, ScanError> {
    if targets.is_empty() {
        return Err(ScanError::InvalidTarget("No targets selected".into()));
    }
    let mut results = Vec::with_capacity(targets.len());
    for target in targets {
        if progress.as_ref().is_some_and(|p| p.is_cancelled()) {
            return Err(ScanError::Cancelled);
        }
        let tree = scan_path_with_progress(target, pref, progress.clone())?;
        results.push((target.clone(), tree));
    }
    Ok(results)
}
