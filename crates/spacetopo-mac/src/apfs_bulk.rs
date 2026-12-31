use std::path::Path;
use std::sync::Arc;

use spacetopo_core::{DiskTree, ScanProgress};

use crate::error::ScanError;

#[cfg(target_os = "macos")]
pub fn scan_directory_with_progress(
    root: &Path,
    progress: Option<Arc<ScanProgress>>,
) -> Result<DiskTree, ScanError> {
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;
    use std::time::Instant;

    use rayon::prelude::*;
    use spacetopo_core::{
        FileCategory, Node, NodeFlags, NodeId, ScanEngineKind, ScanPhase, ScanTimings,
    };

    if !root.exists() {
        return Err(ScanError::InvalidTarget(format!(
            "Path does not exist: {}",
            root.display()
        )));
    }

    let total_start = Instant::now();
    let root_str = root.to_string_lossy().into_owned();
    let is_root_slash = root_str == "/";

    if let Some(p) = &progress {
        p.set_phase(ScanPhase::Reading);
        p.set_mft(true); // Fast APFS getattrlistbulk engine
    }

    let volume_metrics = if is_root_slash {
        crate::volumes::query_volume_metrics("/System/Volumes/Data")
            .or_else(|| crate::volumes::query_volume_metrics("/"))
    } else if root_str.starts_with("/Volumes/") && root_str.matches('/').count() == 2 {
        crate::volumes::query_volume_metrics(&root_str)
    } else {
        None
    };

    // Mountpoints to skip when scanning "/" so APFS Firmlinks & external volumes are never double-counted
    let skip_prefixes: &'static [&'static str] = if is_root_slash {
        &[
            "/System/Volumes/Data",
            "/System/Volumes/VM",
            "/System/Volumes/Preboot",
            "/System/Volumes/Recovery",
            "/System/Volumes/Update",
            "/Volumes",
            "/dev",
            "/net",
            "/home",
        ]
    } else {
        &[]
    };

    struct RawDirResult {
        dir_id: usize,
        entries: Vec<BulkEntry>,
    }

    // BFS level-by-level with Rayon parallelism per level (zero FD exhaustion, high NVMe concurrency)
    let mut all_dirs: Vec<(usize, PathBuf)> = vec![(0, root.to_path_buf())];
    let mut current_frontier: Vec<(usize, PathBuf)> = vec![(0, root.to_path_buf())];
    let mut dir_children_raw: Vec<(usize, Vec<BulkEntry>)> = Vec::new();
    let mut next_dir_id = 1usize;

    let read_start = Instant::now();

    while !current_frontier.is_empty() {
        if progress.as_ref().is_some_and(|p| p.is_cancelled()) {
            return Err(ScanError::Cancelled);
        }

        let prog_ref = progress.as_ref();
        let results: Vec<RawDirResult> = current_frontier
            .par_iter()
            .filter_map(|(dir_id, dir_path)| {
                if prog_ref.is_some_and(|p| p.is_cancelled()) {
                    return None;
                }
                let entries = read_dir_getattrlistbulk(dir_path, skip_prefixes);
                if let Some(p) = prog_ref {
                    p.add_items(entries.len() as u64);
                    let bytes: u64 = entries.iter().map(|e| e.allocated_size).sum();
                    if bytes > 0 {
                        p.add_bytes(bytes);
                    }
                }
                Some(RawDirResult {
                    dir_id: *dir_id,
                    entries,
                })
            })
            .collect();

        if progress.as_ref().is_some_and(|p| p.is_cancelled()) {
            return Err(ScanError::Cancelled);
        }

        let mut next_frontier: Vec<(usize, PathBuf)> = Vec::new();
        for res in results {
            let parent_path = &all_dirs[res.dir_id].1;
            let mut kept_entries = Vec::with_capacity(res.entries.len());
            for entry in res.entries {
                if entry.is_dir && !entry.is_symlink {
                    let child_path = parent_path.join(&entry.name);
                    let child_id = next_dir_id;
                    next_dir_id += 1;
                    all_dirs.push((child_id, child_path.clone()));
                    next_frontier.push((child_id, child_path));
                }
                kept_entries.push(entry);
            }
            dir_children_raw.push((res.dir_id, kept_entries));
        }

        current_frontier = next_frontier;
    }

    let read_parse_ms = read_start.elapsed().as_millis() as u64;

    if let Some(p) = &progress {
        p.set_phase(ScanPhase::BuildingTree);
    }
    let build_start = Instant::now();

    // Build flat Arena DiskTree with (dev_id, file_id) hardlink deduplication
    let mut nodes: Vec<Node> = Vec::with_capacity(dir_children_raw.len() * 8 + 64);
    let mut names = String::with_capacity(dir_children_raw.len() * 64 + 1024);
    let mut ext_map: HashMap<String, u16> = HashMap::new();
    let mut extensions: Vec<String> = vec![String::new()];
    ext_map.insert(String::new(), 0);

    let root_name_off = names.len() as u32;
    names.push_str(&root_str);
    nodes.push(Node {
        parent: NodeId::NONE,
        children_start: 0,
        children_len: 0,
        name_offset: root_name_off,
        name_len: root_str.len() as u16,
        allocated_size: 0,
        logical_size: 0,
        file_count: 0,
        dir_count: 0,
        modified_ts: 0,
        ext_id: 0,
        category: FileCategory::Directory,
        flags: NodeFlags::IS_DIR,
    });

    // Map our BFS dir_id -> DiskTree NodeId
    let mut dir_node_ids: Vec<NodeId> = vec![NodeId::NONE; next_dir_id];
    dir_node_ids[0] = NodeId::ROOT;

    // Sort dir_children_raw by dir_id so parent directories are guaranteed to exist before their children
    dir_children_raw.sort_unstable_by_key(|(did, _)| *did);

    let mut seen_hardlinks: HashSet<(i32, u64)> = HashSet::new();
    let mut hardlink_dedup_count = 0u64;
    let mut hardlink_dedup_bytes = 0u64;

    let mut path_to_dir_id: HashMap<PathBuf, usize> = HashMap::with_capacity(all_dirs.len());
    for (did, p) in &all_dirs {
        path_to_dir_id.insert(p.clone(), *did);
    }

    // Track per-parent child lists for final children_index packing
    let mut children_lists: Vec<Vec<NodeId>> = vec![Vec::new()];

    for (dir_id, entries) in dir_children_raw {
        let parent_nid = dir_node_ids[dir_id];
        if parent_nid.is_none() {
            continue;
        }
        let parent_path = &all_dirs[dir_id].1;

        for e in entries {
            let name_off = names.len() as u32;
            names.push_str(&e.name);
            let name_len = e.name.len().min(u16::MAX as usize) as u16;

            let mut flags = NodeFlags::empty();
            if e.is_dir {
                flags |= NodeFlags::IS_DIR;
            }
            if e.is_symlink {
                flags |= NodeFlags::IS_REPARSE_POINT;
            }

            let (alloc, logic) = if e.is_dir || e.is_symlink {
                (0u64, 0u64)
            } else if e.link_count > 1 && e.file_id != 0 {
                if !seen_hardlinks.insert((e.dev_id, e.file_id)) {
                    flags |= NodeFlags::IS_HARDLINK_ALIAS;
                    hardlink_dedup_count += 1;
                    hardlink_dedup_bytes = hardlink_dedup_bytes.saturating_add(e.allocated_size);
                    (0u64, e.logical_size)
                } else {
                    (e.allocated_size, e.logical_size)
                }
            } else {
                (e.allocated_size, e.logical_size)
            };

            let (ext_id, category) = if e.is_dir {
                (0u16, FileCategory::Directory)
            } else {
                let ext = Path::new(&e.name)
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                let cat = FileCategory::from_extension(&ext);
                let eid = if let Some(&id) = ext_map.get(&ext) {
                    id
                } else if extensions.len() < u16::MAX as usize {
                    let id = extensions.len() as u16;
                    extensions.push(ext.clone());
                    ext_map.insert(ext, id);
                    id
                } else {
                    0
                };
                (eid, cat)
            };

            let nid = NodeId(nodes.len() as u32);
            nodes.push(Node {
                parent: parent_nid,
                children_start: 0,
                children_len: 0,
                name_offset: name_off,
                name_len,
                allocated_size: alloc,
                logical_size: logic,
                file_count: if e.is_dir { 0 } else { 1 },
                dir_count: 0,
                modified_ts: e.modified_ts,
                ext_id,
                category,
                flags,
            });
            children_lists.push(Vec::new());
            children_lists[parent_nid.index()].push(nid);

            if e.is_dir && !e.is_symlink {
                let child_path = parent_path.join(&e.name);
                if let Some(&cid) = path_to_dir_id.get(&child_path) {
                    dir_node_ids[cid] = nid;
                }
            }
        }
    }

    // Flatten children_index
    let mut children_index: Vec<NodeId> = Vec::with_capacity(nodes.len());
    for (idx, list) in children_lists.into_iter().enumerate() {
        nodes[idx].children_start = children_index.len() as u32;
        nodes[idx].children_len = list.len() as u32;
        children_index.extend(list);
    }

    let tree_build_ms = build_start.elapsed().as_millis() as u64;

    if let Some(p) = &progress {
        p.set_phase(ScanPhase::Finalizing);
    }
    let fin_start = Instant::now();

    let mut tree = DiskTree {
        root_path: root_str,
        volume_metrics,
        scan_engine: ScanEngineKind::ApfsBulk,
        scan_duration_ms: 0,
        timings: ScanTimings {
            read_parse_ms,
            tree_build_ms,
            finalize_ms: 0,
        },
        nodes,
        names,
        children_index,
        extensions,
        hardlink_dedup_count,
        hardlink_dedup_bytes,
        system_reserved_bytes: 0,
    };

    tree.finalize();
    let finalize_ms = fin_start.elapsed().as_millis() as u64;
    tree.timings.finalize_ms = finalize_ms;
    tree.scan_duration_ms = total_start.elapsed().as_millis() as u64;

    if let Some(p) = &progress {
        p.set_phase(ScanPhase::Done);
    }

    Ok(tree)
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct AttrList {
    bitmapcount: u16,
    reserved: u16,
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
}

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
struct AttributeSet {
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
}

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
struct AttrReference {
    attr_dataoffset: i32,
    attr_length: u32,
}

#[cfg(target_os = "macos")]
extern "C" {
    fn getattrlistbulk(
        dirfd: libc::c_int,
        alist: *mut AttrList,
        attribute_buffer: *mut libc::c_void,
        buffer_size: libc::size_t,
        options: u64,
    ) -> libc::c_int;
}

#[cfg(target_os = "macos")]
const ATTR_BIT_MAP_COUNT: u16 = 5;
#[cfg(target_os = "macos")]
const ATTR_CMN_NAME: u32 = 0x0000_0001;
#[cfg(target_os = "macos")]
const ATTR_CMN_DEVID: u32 = 0x0000_0002;
#[cfg(target_os = "macos")]
const ATTR_CMN_OBJTYPE: u32 = 0x0000_0008;
#[cfg(target_os = "macos")]
const ATTR_CMN_MODTIME: u32 = 0x0000_0400;
#[cfg(target_os = "macos")]
const ATTR_CMN_FILEID: u32 = 0x0200_0000;
#[cfg(target_os = "macos")]
const ATTR_CMN_ERROR: u32 = 0x2000_0000;
#[cfg(target_os = "macos")]
const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;

#[cfg(target_os = "macos")]
const ATTR_FILE_LINKCOUNT: u32 = 0x0000_0001;
#[cfg(target_os = "macos")]
const ATTR_FILE_DATALENGTH: u32 = 0x0000_0200;
#[cfg(target_os = "macos")]
const ATTR_FILE_DATAALLOCSIZE: u32 = 0x0000_0400;

#[cfg(target_os = "macos")]
const FSOPT_NOFOLLOW: u64 = 0x0000_0001;

#[cfg(target_os = "macos")]
const VREG: u32 = 1;
#[cfg(target_os = "macos")]
const VDIR: u32 = 2;
#[cfg(target_os = "macos")]
const VLNK: u32 = 5;

#[cfg(target_os = "macos")]
struct BulkEntry {
    name: String,
    is_dir: bool,
    is_symlink: bool,
    dev_id: i32,
    file_id: u64,
    link_count: u32,
    logical_size: u64,
    allocated_size: u64,
    modified_ts: i64,
}

#[cfg(target_os = "macos")]
fn read_dir_getattrlistbulk(
    dir_path: &Path,
    skip_prefixes: &[&str],
) -> Vec<BulkEntry> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(c_path) = CString::new(dir_path.as_os_str().as_bytes()) else {
        return Vec::new();
    };
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Vec::new();
    }

    let mut alist = AttrList {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: ATTR_CMN_RETURNED_ATTRS
            | ATTR_CMN_NAME
            | ATTR_CMN_DEVID
            | ATTR_CMN_OBJTYPE
            | ATTR_CMN_MODTIME
            | ATTR_CMN_FILEID
            | ATTR_CMN_ERROR,
        volattr: 0,
        dirattr: 0,
        fileattr: ATTR_FILE_LINKCOUNT | ATTR_FILE_DATALENGTH | ATTR_FILE_DATAALLOCSIZE,
        forkattr: 0,
    };

    // 128 KiB stack/heap batch buffer fetches hundreds of entries in a single kernel call
    let mut buf = vec![0u8; 128 * 1024];
    let mut out = Vec::new();
    let dir_str = dir_path.to_string_lossy();

    loop {
        let count = unsafe {
            getattrlistbulk(
                fd,
                &mut alist,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
                FSOPT_NOFOLLOW,
            )
        };
        if count <= 0 {
            break;
        }

        let mut offset = 0usize;
        for _ in 0..count {
            if offset + 4 > buf.len() {
                break;
            }
            let entry_len = unsafe {
                std::ptr::read_unaligned(buf.as_ptr().add(offset) as *const u32) as usize
            };
            if entry_len < 4 || offset + entry_len > buf.len() {
                break;
            }

            let entry_base = unsafe { buf.as_ptr().add(offset) };
            let mut field = unsafe { entry_base.add(4) };

            let ret_attrs = unsafe { std::ptr::read_unaligned(field as *const AttributeSet) };
            field = unsafe { field.add(std::mem::size_of::<AttributeSet>()) };

            let mut name_str: Option<String> = None;
            let mut dev_id: i32 = 0;
            let mut obj_type: u32 = 0;
            let mut modified_ts: i64 = 0;
            let mut file_id: u64 = 0;
            let mut has_error = false;

            if (ret_attrs.commonattr & ATTR_CMN_NAME) != 0 {
                let r = unsafe { std::ptr::read_unaligned(field as *const AttrReference) };
                if r.attr_dataoffset >= 0 && r.attr_length > 0 {
                    let str_ptr = unsafe { field.add(r.attr_dataoffset as usize) };
                    let raw_len = (r.attr_length as usize).saturating_sub(1); // strip NUL
                    let slice = unsafe { std::slice::from_raw_parts(str_ptr, raw_len) };
                    name_str = Some(String::from_utf8_lossy(slice).into_owned());
                }
                field = unsafe { field.add(std::mem::size_of::<AttrReference>()) };
            }
            if (ret_attrs.commonattr & ATTR_CMN_DEVID) != 0 {
                dev_id = unsafe { std::ptr::read_unaligned(field as *const i32) };
                field = unsafe { field.add(4) };
            }
            if (ret_attrs.commonattr & ATTR_CMN_OBJTYPE) != 0 {
                obj_type = unsafe { std::ptr::read_unaligned(field as *const u32) };
                field = unsafe { field.add(4) };
            }
            if (ret_attrs.commonattr & ATTR_CMN_MODTIME) != 0 {
                let ts = unsafe { std::ptr::read_unaligned(field as *const libc::timespec) };
                modified_ts = ts.tv_sec as i64;
                field = unsafe { field.add(std::mem::size_of::<libc::timespec>()) };
            }
            if (ret_attrs.commonattr & ATTR_CMN_FILEID) != 0 {
                file_id = unsafe { std::ptr::read_unaligned(field as *const u64) };
                field = unsafe { field.add(8) };
            }
            if (ret_attrs.commonattr & ATTR_CMN_ERROR) != 0 {
                let err_code = unsafe { std::ptr::read_unaligned(field as *const u32) };
                if err_code != 0 {
                    has_error = true;
                }
                field = unsafe { field.add(4) };
            }

            let mut link_count = 1u32;
            let mut logical_size = 0u64;
            let mut allocated_size = 0u64;

            if (ret_attrs.fileattr & ATTR_FILE_LINKCOUNT) != 0 {
                link_count = unsafe { std::ptr::read_unaligned(field as *const u32) };
                field = unsafe { field.add(4) };
            }
            if (ret_attrs.fileattr & ATTR_FILE_DATALENGTH) != 0 {
                logical_size =
                    unsafe { std::ptr::read_unaligned(field as *const i64) }.max(0) as u64;
                field = unsafe { field.add(8) };
            }
            if (ret_attrs.fileattr & ATTR_FILE_DATAALLOCSIZE) != 0 {
                allocated_size =
                    unsafe { std::ptr::read_unaligned(field as *const i64) }.max(0) as u64;
            }

            offset += entry_len;

            if has_error {
                continue;
            }
            let Some(name) = name_str else {
                continue;
            };
            if name.is_empty() || name == "." || name == ".." {
                continue;
            }

            let is_dir = obj_type == VDIR;
            let is_symlink = obj_type == VLNK;
            if is_dir && !skip_prefixes.is_empty() {
                let full = if dir_str == "/" {
                    format!("/{name}")
                } else {
                    format!("{dir_str}/{name}")
                };
                if skip_prefixes.iter().any(|&p| full == p) {
                    continue;
                }
            }
            // Only keep regular files, dirs, and symlinks (ignore FIFOs/sockets/block devices)
            if obj_type != VREG && !is_dir && !is_symlink {
                continue;
            }

            out.push(BulkEntry {
                name,
                is_dir,
                is_symlink,
                dev_id,
                file_id,
                link_count,
                logical_size,
                allocated_size,
                modified_ts,
            });
        }
    }

    unsafe {
        libc::close(fd);
    }
    out
}

#[cfg(not(target_os = "macos"))]
pub fn scan_directory_with_progress(
    _root: &Path,
    _progress: Option<Arc<ScanProgress>>,
) -> Result<DiskTree, ScanError> {
    Err(ScanError::InvalidTarget(
        "spacetopo-mac scanner is only available on macOS".into(),
    ))
}
