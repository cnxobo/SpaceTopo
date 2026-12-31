pub mod error;
pub mod ntfs_mft;
pub mod parallel_walk;
pub mod shell;
pub mod volumes;

use std::path::Path;
use std::sync::Arc;

use spacetopo_core::{DiskTree, ScanProgress};

pub use error::ScanError;
pub use shell::{is_elevated, move_to_recycle_bin, relaunch_elevated, reveal_in_explorer};
pub use volumes::{VolumeInfo, list_volumes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanPreference {
    /// Use NTFS $MFT direct read when scanning a local NTFS volume root;
    /// automatically fall back to parallel Win32 walk if elevation is missing or target is a subfolder.
    Auto,
    /// Require NTFS $MFT direct read (return ElevationRequired if not elevated).
    ForceMft,
    /// Always use Win32 parallel directory walk.
    ForceWalk,
}

/// Scans a drive root (e.g. "C:", "C:\") or any directory path.
pub fn scan_path(target: &str, pref: ScanPreference) -> Result<DiskTree, ScanError> {
    scan_path_with_progress(target, pref, None)
}

/// Scans a drive root or directory path while reporting lock-free progress and supporting cancellation.
pub fn scan_path_with_progress(
    target: &str,
    pref: ScanPreference,
    progress: Option<Arc<ScanProgress>>,
) -> Result<DiskTree, ScanError> {
    let drive_letter = parse_volume_root_letter(target);

    if let Some(letter) = drive_letter {
        match pref {
            ScanPreference::ForceMft => {
                return ntfs_mft::scan_ntfs_volume_with_progress(letter, progress);
            }
            ScanPreference::Auto => {
                match ntfs_mft::scan_ntfs_volume_with_progress(letter, progress.clone()) {
                    Ok(tree) => return Ok(tree),
                    Err(ScanError::ElevationRequired) | Err(ScanError::NotNtfs(_)) => {
                        // Fall back to high-speed parallel walk
                    }
                    Err(e) => return Err(e),
                }
            }
            ScanPreference::ForceWalk => {}
        }
    } else if pref == ScanPreference::ForceMft {
        return Err(ScanError::InvalidTarget(format!(
            "MFT mode requires a volume root like C:\\, got: {target}"
        )));
    }

    parallel_walk::scan_directory_with_progress(Path::new(target), progress)
}

/// Scans multiple paths/volumes sequentially (avoiding NVMe/disk contention) and merges them
/// under a single virtual root tree. Also returns each individual scanned tree so callers can cache them separately!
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

fn parse_volume_root_letter(target: &str) -> Option<char> {
    let s = target.trim();
    let bytes = s.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Some((bytes[0] as char).to_ascii_uppercase());
    }
    if bytes.len() == 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return Some((bytes[0] as char).to_ascii_uppercase());
    }
    None
}
