use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Instant;

use rayon::prelude::*;
use spacetopo_core::{
    DiskTree, DiskTreeBuilder, NodeFlags, NodeId, ScanEngineKind, ScanPhase, ScanProgress,
    ScanTimings,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_SPARSE_FILE, FILE_ATTRIBUTE_SYSTEM, FILE_BEGIN, FILE_FLAG_SEQUENTIAL_SCAN,
    FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
    SetFilePointerEx,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{FSCTL_GET_NTFS_VOLUME_DATA, NTFS_VOLUME_DATA_BUFFER};

use crate::error::ScanError;
use crate::volumes::{query_volume_info, query_volume_metrics};

const ATTR_STANDARD_INFORMATION: u32 = 0x10;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_END: u32 = 0xFFFF_FFFF;

const RECORD_FLAG_IN_USE: u16 = 0x0001;
const RECORD_FLAG_DIRECTORY: u16 = 0x0002;
const MFT_ROOT_RECORD: usize = 5;
const NTFS_META_RECORD_LIMIT: usize = 24;

const SLOT_IN_USE: u16 = 1 << 14;
const SLOT_IS_DIR: u16 = 1 << 15;
const NAME_NONE: u32 = u32::MAX;

const WINDOWS_TO_UNIX_EPOCH_SECS: i64 = 11_644_473_600;

struct VolumeHandle(HANDLE);
unsafe impl Send for VolumeHandle {}

impl Drop for VolumeHandle {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE && !self.0.is_null() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Extent {
    lcn: u64,
    cluster_count: u64,
}

#[derive(Clone, Copy)]
struct MftSlot {
    logical_size: u64,
    allocated_size: u64,
    modified_ts: i64,
    first_name: u32,
    flags: u16, // lower bits: NodeFlags, top 2 bits: SLOT_IN_USE | SLOT_IS_DIR
    _pad: u16,
}

impl Default for MftSlot {
    #[inline]
    fn default() -> Self {
        Self {
            logical_size: 0,
            allocated_size: 0,
            modified_ts: 0,
            first_name: NAME_NONE,
            flags: 0,
            _pad: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct CompactName {
    parent_ref: u32,
    next: u32,
    name_off: u32,
    name_len: u16,
    namespace: u8,
    _pad: u8,
}

struct ChunkParsed {
    records: Vec<ParsedRecCompact>,
    names: Vec<ParsedNameCompact>,
    name_bytes: Vec<u8>,
}

#[derive(Clone, Copy)]
struct ParsedRecCompact {
    target_rec: u32,
    is_base: bool,
    is_dir: bool,
    flags: u16,
    modified_ts: i64,
    logical_size: u64,
    allocated_size: u64,
    name_start: u32,
    name_count: u16,
}

#[derive(Clone, Copy)]
struct ParsedNameCompact {
    parent_ref: u32,
    name_off: u32,
    name_len: u16,
    namespace: u8,
}

pub fn scan_ntfs_volume(letter: char) -> Result<DiskTree, ScanError> {
    scan_ntfs_volume_with_progress(letter, None)
}

pub fn scan_ntfs_volume_with_progress(
    letter: char,
    progress: Option<Arc<ScanProgress>>,
) -> Result<DiskTree, ScanError> {
    let total_start = Instant::now();
    if let Some(p) = &progress {
        p.set_is_mft(true);
        p.set_phase(ScanPhase::Preparing);
    }
    let letter = letter.to_ascii_uppercase();
    let root_path = format!("{letter}:\\");

    if let Some(info) = query_volume_info(letter) {
        if !info.is_ntfs {
            return Err(ScanError::NotNtfs(format!("{letter}: ({})", info.filesystem)));
        }
    }

    let device_path = format!("\\\\.\\{letter}:");
    let wide_dev: Vec<u16> = device_path.encode_utf16().chain(std::iter::once(0)).collect();

    let raw_handle = unsafe {
        CreateFileW(
            wide_dev.as_ptr(),
            FILE_READ_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_SEQUENTIAL_SCAN,
            std::ptr::null_mut(),
        )
    };

    if raw_handle == INVALID_HANDLE_VALUE {
        let code = unsafe { GetLastError() };
        if code == ERROR_ACCESS_DENIED {
            return Err(ScanError::ElevationRequired);
        }
        return Err(ScanError::Win32 {
            op: "CreateFileW(volume)",
            code,
        });
    }
    let handle = VolumeHandle(raw_handle);

    let mut vol_data: NTFS_VOLUME_DATA_BUFFER = unsafe { std::mem::zeroed() };
    let mut bytes_returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle.0,
            FSCTL_GET_NTFS_VOLUME_DATA,
            std::ptr::null(),
            0,
            &mut vol_data as *mut _ as *mut _,
            std::mem::size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32,
            &mut bytes_returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        return Err(ScanError::Win32 {
            op: "FSCTL_GET_NTFS_VOLUME_DATA",
            code,
        });
    }

    let bytes_per_sector = vol_data.BytesPerSector.max(512) as usize;
    let bytes_per_cluster = vol_data.BytesPerCluster as u64;
    let record_size = vol_data.BytesPerFileRecordSegment as usize;
    let mft_start_lcn = vol_data.MftStartLcn as u64;
    let mft_valid_len = vol_data.MftValidDataLength as u64;

    if record_size == 0 || bytes_per_cluster == 0 {
        return Err(ScanError::NtfsFormat(
            "Invalid cluster or MFT record size".into(),
        ));
    }

    let mft_extents = read_mft_extents(
        handle.0,
        mft_start_lcn,
        bytes_per_cluster,
        bytes_per_sector,
        record_size,
        mft_valid_len,
    )?;

    let total_records = ((mft_valid_len / record_size as u64) as usize).saturating_add(16);
    if let Some(p) = &progress {
        p.set_bytes_total(mft_valid_len);
        p.set_phase(ScanPhase::Reading);
    }
    let mut slots: Vec<MftSlot> = vec![MftSlot::default(); total_records];
    let mut name_pool: Vec<CompactName> = Vec::with_capacity(total_records);
    let mut name_bytes: Vec<u8> = Vec::with_capacity(total_records.saturating_mul(22));

    // Pipelined I/O reader thread (8 MiB sequential chunks) -> main thread Rayon parallel parse
    let chunk_records = (8 * 1024 * 1024) / record_size;
    let chunk_bytes = chunk_records * record_size;
    let (tx, rx) = mpsc::sync_channel::<Result<(u64, Vec<u8>), ScanError>>(2);
    let reader_progress = progress.clone();

    let reader_handle = thread::spawn(move || {
        let handle = handle; // owned by reader thread
        let mut current_record_num: u64 = 0;
        let mut remaining_valid = mft_valid_len;

        for ext in mft_extents {
            if remaining_valid == 0 {
                break;
            }
            if reader_progress.as_ref().is_some_and(|p| p.is_cancelled()) {
                let _ = tx.send(Err(ScanError::Cancelled));
                return;
            }
            let extent_bytes = (ext.cluster_count * bytes_per_cluster).min(remaining_valid);
            let mut extent_offset = 0u64;
            let base_disk_offset = ext.lcn * bytes_per_cluster;

            if let Err(e) = seek_volume(handle.0, base_disk_offset) {
                let _ = tx.send(Err(e));
                return;
            }

            while extent_offset < extent_bytes {
                if reader_progress.as_ref().is_some_and(|p| p.is_cancelled()) {
                    let _ = tx.send(Err(ScanError::Cancelled));
                    return;
                }
                let to_read = ((extent_bytes - extent_offset) as usize).min(chunk_bytes);
                let aligned_read = (to_read / record_size) * record_size;
                if aligned_read == 0 {
                    break;
                }
                let mut buf = vec![0u8; aligned_read];
                match read_exact_volume(handle.0, &mut buf) {
                    Ok(actual) => {
                        let valid_records = actual / record_size;
                        if valid_records == 0 {
                            break;
                        }
                        buf.truncate(valid_records * record_size);
                        let start_rec = current_record_num;
                        current_record_num += valid_records as u64;
                        extent_offset += actual as u64;
                        remaining_valid = remaining_valid.saturating_sub(actual as u64);
                        if let Some(p) = &reader_progress {
                            p.add_bytes_done(actual as u64);
                        }
                        if tx.send(Ok((start_rec, buf))).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        return;
                    }
                }
            }
        }
    });

    // Sub-batch size per Rayon task to minimize contention and heap allocations
    let sub_batch_records = 512usize;
    let sub_batch_bytes = sub_batch_records * record_size;

    for msg in rx {
        let (start_rec, mut buf) = msg?;
        let batches: Vec<ChunkParsed> = buf
            .par_chunks_mut(sub_batch_bytes)
            .enumerate()
            .map(|(bi, slice)| {
                let base_rec = start_rec + (bi * sub_batch_records) as u64;
                let rec_cnt = slice.len() / record_size;
                let mut out = ChunkParsed {
                    records: Vec::with_capacity(rec_cnt),
                    names: Vec::with_capacity(rec_cnt),
                    name_bytes: Vec::with_capacity(rec_cnt * 24),
                };
                for i in 0..rec_cnt {
                    let rec_slice = &mut slice[i * record_size..(i + 1) * record_size];
                    parse_mft_record_into(
                        rec_slice,
                        base_rec + i as u64,
                        bytes_per_sector,
                        bytes_per_cluster,
                        &mut out,
                    );
                }
                out
            })
            .collect();

        let mut batch_rec_count = 0u64;
        for batch in batches {
            batch_rec_count += batch.records.len() as u64;
            let base_bytes_off = name_bytes.len() as u32;
            name_bytes.extend_from_slice(&batch.name_bytes);

            for rec in batch.records {
                let tid = rec.target_rec as usize;
                if tid >= slots.len() {
                    slots.resize(tid + 1024, MftSlot::default());
                }
                let slot = &mut slots[tid];
                if rec.is_base {
                    slot.flags |= SLOT_IN_USE | rec.flags;
                    if rec.is_dir {
                        slot.flags |= SLOT_IS_DIR;
                    }
                    if rec.modified_ts != 0 {
                        slot.modified_ts = rec.modified_ts;
                    }
                }
                slot.logical_size = slot.logical_size.saturating_add(rec.logical_size);
                slot.allocated_size = slot.allocated_size.saturating_add(rec.allocated_size);

                let n_start = rec.name_start as usize;
                let n_end = n_start + rec.name_count as usize;
                for pn in &batch.names[n_start..n_end] {
                    let pool_idx = name_pool.len() as u32;
                    name_pool.push(CompactName {
                        parent_ref: pn.parent_ref,
                        next: slot.first_name,
                        name_off: base_bytes_off + pn.name_off,
                        name_len: pn.name_len,
                        namespace: pn.namespace,
                        _pad: 0,
                    });
                    slot.first_name = pool_idx;
                }
            }
        }
        if let Some(p) = &progress {
            p.add_items_found(batch_rec_count);
            if p.is_cancelled() {
                return Err(ScanError::Cancelled);
            }
        }
    }

    let _ = reader_handle.join();
    if progress.as_ref().is_some_and(|p| p.is_cancelled()) {
        return Err(ScanError::Cancelled);
    }
    let read_parse_ms = total_start.elapsed().as_millis() as u64;

    // Phase B: Single-pass zero-HashMap tree construction
    if let Some(p) = &progress {
        p.set_phase(ScanPhase::BuildingTree);
    }
    let build_start = Instant::now();
    let slot_len = slots.len();

    // 1. Identify canonical parent for every active directory (flat Vec<u32>, O(1))
    let mut dir_parent_mft = vec![u32::MAX; slot_len];
    let mut dir_canonical_name = vec![NAME_NONE; slot_len];
    let mut active_count = 0usize;

    for rec_num in NTFS_META_RECORD_LIMIT..slot_len {
        let s = slots[rec_num];
        if (s.flags & SLOT_IN_USE) == 0 || s.first_name == NAME_NONE {
            continue;
        }
        active_count += 1;
        if (s.flags & SLOT_IS_DIR) != 0 {
            if let Some(best_idx) = pick_primary_name(s.first_name, &name_pool) {
                dir_canonical_name[rec_num] = best_idx;
                dir_parent_mft[rec_num] = name_pool[best_idx as usize].parent_ref;
            }
        }
    }

    // 2. Memoized reachability from MFT_ROOT_RECORD (5): 0=unvisited, 1=reachable, 2=orphan
    let mut reach = vec![0u8; slot_len];
    if MFT_ROOT_RECORD < slot_len {
        reach[MFT_ROOT_RECORD] = 1;
    }
    let mut path_buf: Vec<usize> = Vec::with_capacity(64);
    for rec_num in NTFS_META_RECORD_LIMIT..slot_len {
        if dir_canonical_name[rec_num] == NAME_NONE || reach[rec_num] != 0 {
            continue;
        }
        path_buf.clear();
        let mut cur = rec_num;
        let result = loop {
            if cur >= slot_len {
                break 2u8;
            }
            if reach[cur] != 0 {
                break reach[cur];
            }
            if path_buf.len() >= 256 || path_buf.contains(&cur) {
                break 2u8;
            }
            path_buf.push(cur);
            let p = dir_parent_mft[cur];
            if p == u32::MAX {
                break 2u8;
            }
            cur = p as usize;
        };
        for &node in &path_buf {
            reach[node] = result;
        }
    }

    // 3. Allocate all reachable directories in DiskTreeBuilder with O(1) rec_num -> NodeId map
    let mut builder = DiskTreeBuilder::new(
        root_path.clone(),
        ScanEngineKind::NtfsMft,
        active_count + 64,
    );
    if let Some(metrics) = query_volume_metrics(&root_path) {
        builder.set_volume_metrics(metrics);
    }

    let mut rec_to_node = vec![NodeId::NONE; slot_len];
    if MFT_ROOT_RECORD < slot_len {
        rec_to_node[MFT_ROOT_RECORD] = NodeId::ROOT;
    }

    for rec_num in NTFS_META_RECORD_LIMIT..slot_len {
        if reach[rec_num] != 1 {
            continue;
        }
        let s = slots[rec_num];
        let name_idx = dir_canonical_name[rec_num] as usize;
        let cn = name_pool[name_idx];
        let name_str = slice_name(&name_bytes, cn.name_off, cn.name_len);
        let nflags = NodeFlags::from_bits_truncate(s.flags & !(SLOT_IN_USE | SLOT_IS_DIR))
            | NodeFlags::IS_DIR;
        let nid = builder.add_node(
            NodeId::NONE,
            name_str,
            0,
            0,
            s.modified_ts,
            nflags,
            rec_num as u64,
        );
        rec_to_node[rec_num] = nid;
    }

    // Patch directory parent NodeIds in O(1)
    for rec_num in NTFS_META_RECORD_LIMIT..slot_len {
        if reach[rec_num] != 1 {
            continue;
        }
        let nid = rec_to_node[rec_num];
        let p_mft = dir_parent_mft[rec_num] as usize;
        let p_node = if p_mft < slot_len {
            rec_to_node[p_mft]
        } else {
            NodeId::NONE
        };
        builder.set_parent(nid, p_node);
    }

    // 4. Insert all files (with hardlink deduplication) directly into DiskTreeBuilder
    let mut name_scratch: Vec<CompactName> = Vec::with_capacity(8);
    let mut dedup_scratch: Vec<CompactName> = Vec::with_capacity(8);

    for rec_num in NTFS_META_RECORD_LIMIT..slot_len {
        let s = slots[rec_num];
        if (s.flags & SLOT_IN_USE) == 0
            || (s.flags & SLOT_IS_DIR) != 0
            || s.first_name == NAME_NONE
        {
            continue;
        }

        // Collect linked names for this record into reusable scratch buffer (zero allocation)
        name_scratch.clear();
        let mut cur = s.first_name;
        while cur != NAME_NONE {
            let cn = name_pool[cur as usize];
            name_scratch.push(cn);
            cur = cn.next;
        }

        deduplicate_compact_names(&name_scratch, &name_bytes, &mut dedup_scratch);
        if dedup_scratch.is_empty() {
            continue;
        }

        let base_flags = NodeFlags::from_bits_truncate(s.flags & !(SLOT_IN_USE | SLOT_IS_DIR));
        let is_hardlinked = dedup_scratch.len() > 1;
        let mut primary_assigned = false;

        for cn in &dedup_scratch {
            let p_mft = cn.parent_ref as usize;
            if p_mft >= slot_len {
                continue;
            }
            let p_node = rec_to_node[p_mft];
            if p_node.is_none() {
                continue;
            }

            let mut f_flags = base_flags;
            if is_hardlinked {
                if !primary_assigned {
                    f_flags |= NodeFlags::IS_HARDLINK_PRIMARY;
                    primary_assigned = true;
                } else {
                    f_flags |= NodeFlags::IS_HARDLINK_ALIAS;
                    builder.record_hardlink_dedup(s.allocated_size);
                }
            }

            let name_str = slice_name(&name_bytes, cn.name_off, cn.name_len);
            builder.add_node(
                p_node,
                name_str,
                s.logical_size,
                s.allocated_size,
                s.modified_ts,
                f_flags,
                rec_num as u64,
            );
        }
    }

    // Free large temporary buffers before finalize
    drop(slots);
    drop(name_pool);
    drop(name_bytes);
    drop(dir_parent_mft);
    drop(dir_canonical_name);
    drop(reach);
    drop(rec_to_node);

    let tree_build_ms = build_start.elapsed().as_millis() as u64;
    let timings = ScanTimings {
        read_parse_ms,
        tree_build_ms,
        finalize_ms: 0,
    };

    if let Some(p) = &progress {
        if p.is_cancelled() {
            return Err(ScanError::Cancelled);
        }
        p.set_phase(ScanPhase::Finalizing);
    }

    let mut tree = builder.finalize_with_timings(0, timings, true);
    tree.scan_duration_ms = total_start.elapsed().as_millis() as u64;
    if let Some(p) = &progress {
        p.set_phase(ScanPhase::Done);
    }
    Ok(tree)
}

#[inline]
fn slice_name(pool: &[u8], off: u32, len: u16) -> &str {
    let start = off as usize;
    let end = start + len as usize;
    // Safety: only valid UTF-8 written via push_str / char::encode_utf8
    unsafe { std::str::from_utf8_unchecked(&pool[start..end]) }
}

fn pick_primary_name(head: u32, pool: &[CompactName]) -> Option<u32> {
    let mut cur = head;
    let mut fallback = None;
    while cur != NAME_NONE {
        let cn = pool[cur as usize];
        if cn.namespace != 2 {
            return Some(cur);
        }
        if fallback.is_none() {
            fallback = Some(cur);
        }
        cur = cn.next;
    }
    fallback
}

fn deduplicate_compact_names(
    raw: &[CompactName],
    name_bytes: &[u8],
    out: &mut Vec<CompactName>,
) {
    out.clear();
    if raw.len() == 1 {
        out.push(raw[0]);
        return;
    }
    for &n in raw {
        if n.namespace == 2 {
            let has_long = raw
                .iter()
                .any(|o| o.parent_ref == n.parent_ref && o.namespace != 2);
            if has_long {
                continue;
            }
        }
        let n_str = slice_name(name_bytes, n.name_off, n.name_len);
        let dup = out.iter().any(|e| {
            e.parent_ref == n.parent_ref
                && slice_name(name_bytes, e.name_off, e.name_len) == n_str
        });
        if !dup {
            out.push(n);
        }
    }
}

fn read_mft_extents(
    handle: HANDLE,
    mft_start_lcn: u64,
    bytes_per_cluster: u64,
    bytes_per_sector: usize,
    record_size: usize,
    mft_valid_len: u64,
) -> Result<Vec<Extent>, ScanError> {
    let mut rec0 = vec![0u8; record_size];
    seek_volume(handle, mft_start_lcn * bytes_per_cluster)?;
    let got = read_exact_volume(handle, &mut rec0)?;
    if got < record_size {
        return Err(ScanError::NtfsFormat("Failed to read MFT record #0".into()));
    }

    if !apply_usa_fixup(&mut rec0, bytes_per_sector) {
        return Err(ScanError::NtfsFormat(
            "USA fixup failed on MFT record #0".into(),
        ));
    }

    let first_attr = u16::from_le_bytes([rec0[20], rec0[21]]) as usize;
    let mut pos = first_attr;
    let mut extents = Vec::new();

    while pos + 8 <= record_size {
        let attr_type = u32::from_le_bytes([rec0[pos], rec0[pos + 1], rec0[pos + 2], rec0[pos + 3]]);
        if attr_type == ATTR_END {
            break;
        }
        let attr_len =
            u32::from_le_bytes([rec0[pos + 4], rec0[pos + 5], rec0[pos + 6], rec0[pos + 7]])
                as usize;
        if attr_len == 0 || pos + attr_len > record_size {
            break;
        }

        if attr_type == ATTR_DATA {
            let non_resident = rec0[pos + 8];
            let name_len = rec0[pos + 9];
            if non_resident != 0 && name_len == 0 && pos + 64 <= record_size {
                let run_offset = u16::from_le_bytes([rec0[pos + 32], rec0[pos + 33]]) as usize;
                if run_offset < attr_len {
                    parse_data_runs_into_extents(
                        &rec0[pos + run_offset..pos + attr_len],
                        &mut extents,
                    );
                }
            }
        }
        pos += attr_len;
    }

    if extents.is_empty() {
        let clusters = (mft_valid_len + bytes_per_cluster - 1) / bytes_per_cluster;
        extents.push(Extent {
            lcn: mft_start_lcn,
            cluster_count: clusters,
        });
    }

    Ok(extents)
}

fn parse_mft_record_into(
    rec: &mut [u8],
    record_num: u64,
    bytes_per_sector: usize,
    bytes_per_cluster: u64,
    out: &mut ChunkParsed,
) {
    if rec.len() < 48 || &rec[0..4] != b"FILE" {
        return;
    }
    let flags_raw = u16::from_le_bytes([rec[22], rec[23]]);
    if (flags_raw & RECORD_FLAG_IN_USE) == 0 {
        return;
    }

    if !apply_usa_fixup(rec, bytes_per_sector) {
        return;
    }

    let is_dir = (flags_raw & RECORD_FLAG_DIRECTORY) != 0;
    let base_ref_raw = u64::from_le_bytes([
        rec[32], rec[33], rec[34], rec[35], rec[36], rec[37], rec[38], rec[39],
    ]);
    let base_record = base_ref_raw & 0x0000_FFFF_FFFF_FFFF;
    let is_base = base_record == 0;
    let target_rec = if is_base { record_num } else { base_record };
    if target_rec > u32::MAX as u64 {
        return;
    }

    let first_attr = u16::from_le_bytes([rec[20], rec[21]]) as usize;
    let mut pos = first_attr;

    let mut node_flags = NodeFlags::empty();
    let mut modified_ts = 0i64;
    let mut logical_size = 0u64;
    let mut allocated_size = 0u64;
    let name_start = out.names.len() as u32;
    let mut name_count = 0u16;

    while pos + 8 <= rec.len() {
        let attr_type = u32::from_le_bytes([rec[pos], rec[pos + 1], rec[pos + 2], rec[pos + 3]]);
        if attr_type == ATTR_END {
            break;
        }
        let attr_len =
            u32::from_le_bytes([rec[pos + 4], rec[pos + 5], rec[pos + 6], rec[pos + 7]]) as usize;
        if attr_len < 16 || pos + attr_len > rec.len() {
            break;
        }

        let non_resident = rec[pos + 8];
        let attr = &rec[pos..pos + attr_len];

        match attr_type {
            ATTR_STANDARD_INFORMATION if non_resident == 0 && attr.len() >= 24 => {
                let val_off = u16::from_le_bytes([attr[20], attr[21]]) as usize;
                let val_len = u32::from_le_bytes([attr[16], attr[17], attr[18], attr[19]]) as usize;
                if val_off + val_len <= attr.len() && val_len >= 36 {
                    let v = &attr[val_off..val_off + val_len];
                    let mtime_ft = i64::from_le_bytes([
                        v[8], v[9], v[10], v[11], v[12], v[13], v[14], v[15],
                    ]);
                    modified_ts = filetime_to_unix_secs(mtime_ft);

                    let dos_attrs = u32::from_le_bytes([v[32], v[33], v[34], v[35]]);
                    if (dos_attrs & FILE_ATTRIBUTE_HIDDEN) != 0 {
                        node_flags |= NodeFlags::IS_HIDDEN;
                    }
                    if (dos_attrs & FILE_ATTRIBUTE_SYSTEM) != 0 {
                        node_flags |= NodeFlags::IS_SYSTEM;
                    }
                    if (dos_attrs & FILE_ATTRIBUTE_SPARSE_FILE) != 0 {
                        node_flags |= NodeFlags::IS_SPARSE;
                    }
                    if (dos_attrs & FILE_ATTRIBUTE_COMPRESSED) != 0 {
                        node_flags |= NodeFlags::IS_COMPRESSED;
                    }
                    if (dos_attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                        node_flags |= NodeFlags::IS_REPARSE_POINT;
                    }
                }
            }
            ATTR_FILE_NAME if non_resident == 0 && attr.len() >= 24 => {
                let val_off = u16::from_le_bytes([attr[20], attr[21]]) as usize;
                let val_len = u32::from_le_bytes([attr[16], attr[17], attr[18], attr[19]]) as usize;
                if val_off + val_len <= attr.len() && val_len >= 66 {
                    let v = &attr[val_off..val_off + val_len];
                    let parent_raw = u64::from_le_bytes([
                        v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7],
                    ]);
                    let parent_ref = parent_raw & 0x0000_FFFF_FFFF_FFFF;
                    let name_chars = v[64] as usize;
                    let namespace = v[65];
                    let name_byte_len = name_chars * 2;
                    if parent_ref <= u32::MAX as u64 && 66 + name_byte_len <= v.len() {
                        let name_off = out.name_bytes.len() as u32;
                        decode_utf16le_into(&v[66..66 + name_byte_len], &mut out.name_bytes);
                        let utf8_len = (out.name_bytes.len() as u32 - name_off) as u16;
                        out.names.push(ParsedNameCompact {
                            parent_ref: parent_ref as u32,
                            name_off,
                            name_len: utf8_len,
                            namespace,
                        });
                        name_count = name_count.saturating_add(1);
                    }
                }
            }
            ATTR_DATA => {
                if non_resident == 0 {
                    if attr.len() >= 24 {
                        let val_len =
                            u32::from_le_bytes([attr[16], attr[17], attr[18], attr[19]]) as u64;
                        logical_size = logical_size.saturating_add(val_len);
                    }
                } else if attr.len() >= 64 {
                    let lowest_vcn = u64::from_le_bytes([
                        attr[16], attr[17], attr[18], attr[19], attr[20], attr[21], attr[22],
                        attr[23],
                    ]);
                    if lowest_vcn == 0 {
                        let data_sz = u64::from_le_bytes([
                            attr[48], attr[49], attr[50], attr[51], attr[52], attr[53], attr[54],
                            attr[55],
                        ]);
                        logical_size = logical_size.saturating_add(data_sz);
                    }
                    let run_offset = u16::from_le_bytes([attr[32], attr[33]]) as usize;
                    if run_offset < attr.len() {
                        let real_clusters = count_allocated_clusters(&attr[run_offset..]);
                        allocated_size = allocated_size
                            .saturating_add(real_clusters.saturating_mul(bytes_per_cluster));
                    }
                }
            }
            _ => {}
        }

        pos += attr_len;
    }

    out.records.push(ParsedRecCompact {
        target_rec: target_rec as u32,
        is_base,
        is_dir,
        flags: node_flags.bits(),
        modified_ts,
        logical_size,
        allocated_size,
        name_start,
        name_count,
    });
}

/// Fast zero-allocation UTF-16LE -> UTF-8 decoder directly into target byte buffer.
fn decode_utf16le_into(src: &[u8], dst: &mut Vec<u8>) {
    // Fast path: pure ASCII filenames (95%+ of Windows system/code files)
    let mut all_ascii = true;
    for chunk in src.chunks_exact(2) {
        if chunk[1] != 0 || chunk[0] >= 0x80 {
            all_ascii = false;
            break;
        }
    }
    if all_ascii {
        dst.reserve(src.len() / 2);
        for chunk in src.chunks_exact(2) {
            dst.push(chunk[0]);
        }
        return;
    }

    let iter = src
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]));
    let mut tmp = [0u8; 4];
    for ch in std::char::decode_utf16(iter) {
        let c = ch.unwrap_or(char::REPLACEMENT_CHARACTER);
        let encoded = c.encode_utf8(&mut tmp);
        dst.extend_from_slice(encoded.as_bytes());
    }
}

fn apply_usa_fixup(rec: &mut [u8], bytes_per_sector: usize) -> bool {
    if rec.len() < 8 {
        return false;
    }
    let usa_offset = u16::from_le_bytes([rec[4], rec[5]]) as usize;
    let usa_count = u16::from_le_bytes([rec[6], rec[7]]) as usize;
    if usa_count < 2 || usa_offset + usa_count * 2 > rec.len() {
        return false;
    }

    let usn = [rec[usa_offset], rec[usa_offset + 1]];
    for i in 1..usa_count {
        let sector_end = i * bytes_per_sector;
        if sector_end > rec.len() {
            break;
        }
        let fix_pos = sector_end - 2;
        if rec[fix_pos] != usn[0] || rec[fix_pos + 1] != usn[1] {
            return false;
        }
        let repl_off = usa_offset + i * 2;
        rec[fix_pos] = rec[repl_off];
        rec[fix_pos + 1] = rec[repl_off + 1];
    }
    true
}

fn count_allocated_clusters(runs: &[u8]) -> u64 {
    let mut pos = 0usize;
    let mut total_clusters = 0u64;

    while pos < runs.len() {
        let header = runs[pos];
        if header == 0 {
            break;
        }
        let len_size = (header & 0x0F) as usize;
        let off_size = ((header >> 4) & 0x0F) as usize;
        pos += 1;
        if len_size == 0 || pos + len_size + off_size > runs.len() {
            break;
        }

        let mut run_len = 0u64;
        for i in 0..len_size {
            run_len |= (runs[pos + i] as u64) << (i * 8);
        }
        pos += len_size + off_size;

        if off_size > 0 {
            total_clusters = total_clusters.saturating_add(run_len);
        }
    }
    total_clusters
}

fn parse_data_runs_into_extents(runs: &[u8], out: &mut Vec<Extent>) {
    let mut pos = 0usize;
    let mut cur_lcn: i64 = 0;

    while pos < runs.len() {
        let header = runs[pos];
        if header == 0 {
            break;
        }
        let len_size = (header & 0x0F) as usize;
        let off_size = ((header >> 4) & 0x0F) as usize;
        pos += 1;
        if len_size == 0 || pos + len_size + off_size > runs.len() {
            break;
        }

        let mut run_len = 0u64;
        for i in 0..len_size {
            run_len |= (runs[pos + i] as u64) << (i * 8);
        }
        pos += len_size;

        if off_size > 0 {
            let mut delta: i64 = 0;
            for i in 0..off_size {
                delta |= (runs[pos + i] as i64) << (i * 8);
            }
            if off_size < 8 && (runs[pos + off_size - 1] & 0x80) != 0 {
                delta |= !0i64 << (off_size * 8);
            }
            cur_lcn += delta;
            if cur_lcn >= 0 && run_len > 0 {
                out.push(Extent {
                    lcn: cur_lcn as u64,
                    cluster_count: run_len,
                });
            }
        }
        pos += off_size;
    }
}

#[inline]
fn filetime_to_unix_secs(ft: i64) -> i64 {
    if ft <= 0 {
        return 0;
    }
    (ft / 10_000_000) - WINDOWS_TO_UNIX_EPOCH_SECS
}

fn seek_volume(handle: HANDLE, offset: u64) -> Result<(), ScanError> {
    let mut new_pos = 0i64;
    let ok = unsafe { SetFilePointerEx(handle, offset as i64, &mut new_pos, FILE_BEGIN) };
    if ok == 0 {
        return Err(ScanError::Win32 {
            op: "SetFilePointerEx",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

fn read_exact_volume(handle: HANDLE, buf: &mut [u8]) -> Result<usize, ScanError> {
    let mut total = 0usize;
    while total < buf.len() {
        let mut got = 0u32;
        let to_read = (buf.len() - total).min(u32::MAX as usize) as u32;
        let ok = unsafe {
            ReadFile(
                handle,
                buf[total..].as_mut_ptr(),
                to_read,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(ScanError::Win32 {
                op: "ReadFile($MFT)",
                code: unsafe { GetLastError() },
            });
        }
        if got == 0 {
            break;
        }
        total += got as usize;
    }
    Ok(total)
}
