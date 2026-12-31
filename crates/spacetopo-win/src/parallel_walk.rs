use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use rayon::prelude::*;
use spacetopo_core::{
    DiskTree, DiskTreeBuilder, NodeFlags, NodeId, ScanEngineKind, ScanPhase, ScanProgress,
};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE, FILE_ATTRIBUTE_SYSTEM,
    FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic, FindExSearchNameMatch,
    FindFirstFileExW, FindNextFileW, GetCompressedFileSizeW, WIN32_FIND_DATAW,
};

use crate::error::ScanError;
use crate::volumes::query_volume_metrics;

const WINDOWS_TO_UNIX_EPOCH_SECS: i64 = 11_644_473_600;
const DEFAULT_CLUSTER_SIZE: u64 = 4096;

struct WalkEntry {
    name: String,
    is_dir: bool,
    logical_size: u64,
    allocated_size: u64,
    modified_ts: i64,
    flags: NodeFlags,
    children: Vec<WalkEntry>,
}

pub fn scan_directory(root: &Path) -> Result<DiskTree, ScanError> {
    scan_directory_with_progress(root, None)
}

pub fn scan_directory_with_progress(
    root: &Path,
    progress: Option<Arc<ScanProgress>>,
) -> Result<DiskTree, ScanError> {
    let start = Instant::now();
    if !root.exists() {
        return Err(ScanError::InvalidTarget(format!(
            "Path does not exist: {}",
            root.display()
        )));
    }
    if let Some(p) = &progress {
        p.set_is_mft(false);
        p.set_phase(ScanPhase::Reading);
    }

    let root_str = root.to_string_lossy().into_owned();
    let entries = walk_dir_parallel(root, progress.as_deref());
    if progress.as_deref().is_some_and(|p| p.is_cancelled()) {
        return Err(ScanError::Cancelled);
    }

    if let Some(p) = &progress {
        p.set_phase(ScanPhase::BuildingTree);
    }
    let mut builder = DiskTreeBuilder::new(root_str.clone(), ScanEngineKind::ParallelWalk, 65_536);
    let is_volume_root = is_drive_root(&root_str);
    if is_volume_root {
        if let Some(metrics) = query_volume_metrics(&root_str) {
            builder.set_volume_metrics(metrics);
        }
    }

    insert_entries(&mut builder, NodeId::ROOT, entries);
    if let Some(p) = &progress {
        p.set_phase(ScanPhase::Finalizing);
    }
    let elapsed_ms = start.elapsed().as_millis() as u64;
    let tree = builder.finalize(elapsed_ms, is_volume_root);
    if let Some(p) = &progress {
        p.set_phase(ScanPhase::Done);
    }
    Ok(tree)
}

fn insert_entries(builder: &mut DiskTreeBuilder, parent: NodeId, entries: Vec<WalkEntry>) {
    for e in entries {
        let id = builder.add_node(
            parent,
            &e.name,
            e.logical_size,
            e.allocated_size,
            e.modified_ts,
            e.flags,
            0,
        );
        if e.is_dir && !e.children.is_empty() {
            insert_entries(builder, id, e.children);
        }
    }
}

fn walk_dir_parallel(dir: &Path, progress: Option<&ScanProgress>) -> Vec<WalkEntry> {
    if progress.is_some_and(|p| p.is_cancelled()) {
        return Vec::new();
    }
    let mut pattern: Vec<u16> = dir.as_os_str().encode_wide().collect();
    if !pattern.ends_with(&[b'\\' as u16]) && !pattern.ends_with(&[b'/' as u16]) {
        pattern.push(b'\\' as u16);
    }
    pattern.push(b'*' as u16);
    pattern.push(0);

    let mut find_data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    let handle = unsafe {
        FindFirstFileExW(
            pattern.as_ptr(),
            FindExInfoBasic,
            &mut find_data as *mut _ as *mut _,
            FindExSearchNameMatch,
            std::ptr::null(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Vec::new();
    }

    let mut files = Vec::new();
    let mut subdirs: Vec<(String, PathBuf, i64, NodeFlags)> = Vec::new();

    loop {
        let name_len = find_data
            .cFileName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(find_data.cFileName.len());
        let name = OsString::from_wide(&find_data.cFileName[..name_len])
            .to_string_lossy()
            .into_owned();

        if name != "." && name != ".." {
            let attrs = find_data.dwFileAttributes;
            let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
            let is_reparse = (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0;

            let mut flags = NodeFlags::empty();
            if is_dir {
                flags |= NodeFlags::IS_DIR;
            }
            if (attrs & FILE_ATTRIBUTE_HIDDEN) != 0 {
                flags |= NodeFlags::IS_HIDDEN;
            }
            if (attrs & FILE_ATTRIBUTE_SYSTEM) != 0 {
                flags |= NodeFlags::IS_SYSTEM;
            }
            if (attrs & FILE_ATTRIBUTE_SPARSE_FILE) != 0 {
                flags |= NodeFlags::IS_SPARSE;
            }
            if (attrs & FILE_ATTRIBUTE_COMPRESSED) != 0 {
                flags |= NodeFlags::IS_COMPRESSED;
            }
            if is_reparse {
                flags |= NodeFlags::IS_REPARSE_POINT;
            }

            let ft = ((find_data.ftLastWriteTime.dwHighDateTime as i64) << 32)
                | (find_data.ftLastWriteTime.dwLowDateTime as i64);
            let modified_ts = if ft > 0 {
                (ft / 10_000_000) - WINDOWS_TO_UNIX_EPOCH_SECS
            } else {
                0
            };

            if is_dir {
                if !is_reparse {
                    subdirs.push((name, dir.join(&find_data_name(&find_data, name_len)), modified_ts, flags));
                } else {
                    files.push(WalkEntry {
                        name,
                        is_dir: true,
                        logical_size: 0,
                        allocated_size: 0,
                        modified_ts,
                        flags,
                        children: Vec::new(),
                    });
                }
            } else {
                let logical_size = ((find_data.nFileSizeHigh as u64) << 32)
                    | (find_data.nFileSizeLow as u64);
                let allocated_size = if (attrs & (FILE_ATTRIBUTE_SPARSE_FILE | FILE_ATTRIBUTE_COMPRESSED)) != 0 {
                    query_compressed_size(&dir.join(&name)).unwrap_or_else(|| align_cluster(logical_size))
                } else {
                    align_cluster(logical_size)
                };

                files.push(WalkEntry {
                    name,
                    is_dir: false,
                    logical_size,
                    allocated_size,
                    modified_ts,
                    flags,
                    children: Vec::new(),
                });
            }
        }

        let next_ok = unsafe { FindNextFileW(handle, &mut find_data) };
        if next_ok == 0 {
            break;
        }
    }

    unsafe { FindClose(handle) };

    if let Some(p) = progress {
        let dir_bytes: u64 = files.iter().map(|f| f.allocated_size).sum();
        p.add_items_found((files.len() + subdirs.len()) as u64);
        p.add_bytes_done(dir_bytes);
    }

    let dir_entries: Vec<WalkEntry> = subdirs
        .into_par_iter()
        .map(|(name, path, modified_ts, flags)| {
            let children = walk_dir_parallel(&path, progress);
            WalkEntry {
                name,
                is_dir: true,
                logical_size: 0,
                allocated_size: 0,
                modified_ts,
                flags,
                children,
            }
        })
        .collect();

    files.extend(dir_entries);
    files
}

fn find_data_name(fd: &WIN32_FIND_DATAW, len: usize) -> OsString {
    OsString::from_wide(&fd.cFileName[..len])
}

#[inline]
fn align_cluster(size: u64) -> u64 {
    if size == 0 {
        0
    } else {
        (size + DEFAULT_CLUSTER_SIZE - 1) & !(DEFAULT_CLUSTER_SIZE - 1)
    }
}

fn query_compressed_size(path: &Path) -> Option<u64> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut high = 0u32;
    let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &mut high) };
    if low == u32::MAX {
        return None;
    }
    Some(((high as u64) << 32) | (low as u64))
}

fn is_drive_root(s: &str) -> bool {
    let b = s.trim().as_bytes();
    (b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || (b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
}
