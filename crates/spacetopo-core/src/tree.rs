use std::collections::HashMap;

use crate::node::{FileCategory, Node, NodeFlags, NodeId, SizeMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanEngineKind {
    NtfsMft,
    ApfsBulk,
    ParallelWalk,
}

impl ScanEngineKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::NtfsMft | Self::ApfsBulk => "极速引擎",
            Self::ParallelWalk => "标准引擎",
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct VolumeMetrics {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScanTimings {
    pub read_parse_ms: u64,
    pub tree_build_ms: u64,
    pub finalize_ms: u64,
}

#[derive(Debug)]
pub struct DiskTree {
    pub root_path: String,
    pub volume_metrics: Option<VolumeMetrics>,
    pub scan_engine: ScanEngineKind,
    pub scan_duration_ms: u64,
    pub timings: ScanTimings,
    pub nodes: Vec<Node>,
    pub names: String,
    pub children_index: Vec<NodeId>,
    pub extensions: Vec<String>,
    pub hardlink_dedup_count: u64,
    pub hardlink_dedup_bytes: u64,
    pub system_reserved_bytes: u64,
}

impl DiskTree {
    #[inline]
    pub fn root(&self) -> NodeId {
        NodeId::ROOT
    }

    #[inline]
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.index()]
    }

    #[inline]
    pub fn node_name(&self, id: NodeId) -> &str {
        let n = &self.nodes[id.index()];
        let start = n.name_offset as usize;
        let end = start + n.name_len as usize;
        &self.names[start..end]
    }

    #[inline]
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        let n = &self.nodes[id.index()];
        let start = n.children_start as usize;
        let end = start + n.children_len as usize;
        &self.children_index[start..end]
    }

    pub fn full_path(&self, id: NodeId) -> String {
        if id == NodeId::ROOT {
            return self.root_path.clone();
        }
        let mut parts = Vec::new();
        let mut cur = id;
        while cur != NodeId::ROOT && !cur.is_none() {
            parts.push(self.node_name(cur));
            cur = self.nodes[cur.index()].parent;
        }
        parts.reverse();

        // If the first path segment is already an absolute root (e.g. "C:\" on Windows or "/" / "/Volumes/..." on macOS),
        // start directly from it rather than prefixing the virtual merged root label.
        let starts_with_abs = parts.first().is_some_and(|p| {
            p.starts_with('/') || (p.len() >= 2 && p.as_bytes()[1] == b':')
        });

        let mut out = if starts_with_abs {
            String::new()
        } else {
            self.root_path.clone()
        };

        let sep = std::path::MAIN_SEPARATOR;
        for part in parts {
            if !out.is_empty() && !out.ends_with('\\') && !out.ends_with('/') {
                out.push(sep);
            }
            out.push_str(part);
        }
        out
    }

    pub fn top_children(&self, id: NodeId, limit: usize) -> &[NodeId] {
        let all = self.children(id);
        let len = all.len().min(limit);
        &all[..len]
    }

    /// Recursively finds the largest individual files inside `root`, optionally filtered.
    /// Returns `(matched_file_count, matched_total_bytes, top_files_desc)`.
    pub fn top_files_recursive(
        &self,
        root: NodeId,
        mode: SizeMode,
        filter: Option<&crate::filter::FilterQuery>,
        limit: usize,
    ) -> (u64, u64, Vec<NodeId>) {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;

        let active_filter = filter.filter(|f| !f.is_empty());
        let mut heap: BinaryHeap<Reverse<(u64, NodeId)>> = BinaryHeap::with_capacity(limit + 1);
        let mut stack = Vec::with_capacity(256);
        stack.push(root);

        let mut matched_count = 0u64;
        let mut matched_bytes = 0u64;

        while let Some(dir) = stack.pop() {
            for &cid in self.children(dir) {
                let n = self.node(cid);
                let sz = n.size(mode);
                if sz == 0 {
                    continue;
                }
                if n.is_dir() {
                    if let Some(f) = active_filter {
                        if !f.exclude_terms.is_empty() && !f.matches(self, cid, mode) {
                            continue;
                        }
                    }
                    stack.push(cid);
                } else {
                    if n.flags.contains(NodeFlags::IS_VIRTUAL_SYSTEM) {
                        continue;
                    }
                    if let Some(f) = active_filter {
                        if !f.matches(self, cid, mode) {
                            continue;
                        }
                    }
                    matched_count += 1;
                    matched_bytes = matched_bytes.saturating_add(sz);

                    if heap.len() < limit {
                        heap.push(Reverse((sz, cid)));
                    } else if let Some(&Reverse((min_sz, _))) = heap.peek() {
                        if sz > min_sz {
                            heap.pop();
                            heap.push(Reverse((sz, cid)));
                        }
                    }
                }
            }
        }

        let mut out: Vec<(u64, NodeId)> = heap.into_iter().map(|Reverse(x)| x).collect();
        out.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        (
            matched_count,
            matched_bytes,
            out.into_iter().map(|(_, id)| id).collect(),
        )
    }

    /// Computes byte totals per FileCategory for direct children of `dir`.
    pub fn category_breakdown(&self, dir: NodeId, mode: SizeMode) -> Vec<(FileCategory, u64)> {
        let mut totals = [0u64; 11];
        for &cid in self.children(dir) {
            let n = self.node(cid);
            let sz = n.size(mode);
            if sz == 0 {
                continue;
            }
            totals[n.category as usize] = totals[n.category as usize].saturating_add(sz);
        }
        let cats = [
            FileCategory::Directory,
            FileCategory::Video,
            FileCategory::Audio,
            FileCategory::Image,
            FileCategory::Archive,
            FileCategory::Code,
            FileCategory::Document,
            FileCategory::Executable,
            FileCategory::CacheLog,
            FileCategory::System,
            FileCategory::Other,
        ];
        let mut out: Vec<(FileCategory, u64)> = cats
            .into_iter()
            .filter_map(|c| {
                let v = totals[c as usize];
                if v > 0 { Some((c, v)) } else { None }
            })
            .collect();
        out.sort_unstable_by(|a, b| b.1.cmp(&a.1));
        out
    }

    /// Deducts removed nodes from their ancestors in-place so the UI updates instantly without rescanning.
    pub fn remove_nodes_inplace(&mut self, removed: &[NodeId]) {
        for &id in removed {
            if id == NodeId::ROOT || id.index() >= self.nodes.len() {
                continue;
            }
            let alloc = self.nodes[id.index()].allocated_size;
            let logic = self.nodes[id.index()].logical_size;
            let is_dir = self.nodes[id.index()].is_dir();
            let files = if is_dir { self.nodes[id.index()].file_count } else { 1 };
            let dirs = if is_dir { self.nodes[id.index()].dir_count + 1 } else { 0 };

            self.nodes[id.index()].allocated_size = 0;
            self.nodes[id.index()].logical_size = 0;
            self.nodes[id.index()].children_len = 0;

            let mut cur = self.nodes[id.index()].parent;
            while !cur.is_none() && cur.index() < self.nodes.len() {
                let p = &mut self.nodes[cur.index()];
                p.allocated_size = p.allocated_size.saturating_sub(alloc);
                p.logical_size = p.logical_size.saturating_sub(logic);
                p.file_count = p.file_count.saturating_sub(files);
                p.dir_count = p.dir_count.saturating_sub(dirs);
                cur = p.parent;
            }
        }
    }

    /// Merges multiple scanned `DiskTree`s (e.g. C:\ and D:\) under a single virtual root node.
    pub fn merge_trees(label: impl Into<String>, trees: Vec<DiskTree>) -> DiskTree {
        let label = label.into();
        let total_nodes: usize = 1 + trees.iter().map(|t| t.nodes.len()).sum::<usize>();
        let total_names: usize = label.len() + trees.iter().map(|t| t.names.len()).sum::<usize>();
        let total_children: usize =
            trees.len() + trees.iter().map(|t| t.children_index.len()).sum::<usize>();

        let mut nodes = Vec::with_capacity(total_nodes);
        let mut names = String::with_capacity(total_names);
        let mut children_index = Vec::with_capacity(total_children);

        let root_name_len = label.len().min(u16::MAX as usize) as u16;
        names.push_str(&label[..root_name_len as usize]);

        let mut sum_logical = 0u64;
        let mut sum_allocated = 0u64;
        let mut sum_files = 0u32;
        let mut sum_dirs = 0u32;
        let mut sum_duration = 0u64;
        let mut sum_hardlink_count = 0u64;
        let mut sum_hardlink_bytes = 0u64;
        let mut sum_reserved = 0u64;
        let mut total_vol = VolumeMetrics::default();
        let mut has_vol = false;
        let mut any_mft = false;

        // Placeholder root at index 0
        nodes.push(Node {
            parent: NodeId::NONE,
            children_start: 0,
            children_len: trees.len() as u32,
            name_offset: 0,
            name_len: root_name_len,
            ext_id: 0,
            flags: NodeFlags::IS_DIR,
            category: FileCategory::Directory,
            logical_size: 0,
            allocated_size: 0,
            file_count: 0,
            dir_count: 0,
            modified_ts: 0,
            mft_record: 0,
        });

        // Reserve root's direct children slice at index 0..trees.len()
        children_index.resize(trees.len(), NodeId::NONE);

        let mut ext_map: HashMap<String, u16> = HashMap::with_capacity(256);
        ext_map.insert(String::new(), 0);
        let mut extensions = vec![String::new()];

        let mut root_child_ids = Vec::with_capacity(trees.len());

        for t in trees {
            if t.scan_engine == ScanEngineKind::NtfsMft {
                any_mft = true;
            }
            sum_duration = sum_duration.saturating_add(t.scan_duration_ms);
            sum_hardlink_count = sum_hardlink_count.saturating_add(t.hardlink_dedup_count);
            sum_hardlink_bytes = sum_hardlink_bytes.saturating_add(t.hardlink_dedup_bytes);
            sum_reserved = sum_reserved.saturating_add(t.system_reserved_bytes);
            if let Some(vm) = t.volume_metrics {
                has_vol = true;
                total_vol.total_bytes = total_vol.total_bytes.saturating_add(vm.total_bytes);
                total_vol.used_bytes = total_vol.used_bytes.saturating_add(vm.used_bytes);
                total_vol.free_bytes = total_vol.free_bytes.saturating_add(vm.free_bytes);
            }

            let tr = t.node(NodeId::ROOT);
            sum_logical = sum_logical.saturating_add(tr.logical_size);
            sum_allocated = sum_allocated.saturating_add(tr.allocated_size);
            sum_files = sum_files.saturating_add(tr.file_count);
            sum_dirs = sum_dirs.saturating_add(tr.dir_count).saturating_add(1);

            // Remap extension IDs from this tree into merged extensions table
            let mut ext_remap = vec![0u16; t.extensions.len()];
            for (old_id, ext_str) in t.extensions.into_iter().enumerate() {
                if old_id == 0 {
                    continue;
                }
                if let Some(&new_id) = ext_map.get(&ext_str) {
                    ext_remap[old_id] = new_id;
                } else if extensions.len() < u16::MAX as usize {
                    let new_id = extensions.len() as u16;
                    extensions.push(ext_str.clone());
                    ext_map.insert(ext_str, new_id);
                    ext_remap[old_id] = new_id;
                }
            }

            let node_base = nodes.len() as u32;
            let name_base = names.len() as u32;
            let child_base = children_index.len() as u32;

            names.push_str(&t.names);
            for cid in t.children_index {
                children_index.push(if cid.is_none() {
                    NodeId::NONE
                } else {
                    NodeId(cid.0 + node_base)
                });
            }

            for (i, mut n) in t.nodes.into_iter().enumerate() {
                n.parent = if i == 0 {
                    NodeId::ROOT
                } else if n.parent.is_none() {
                    NodeId::NONE
                } else {
                    NodeId(n.parent.0 + node_base)
                };
                n.children_start += child_base;
                n.name_offset += name_base;
                n.ext_id = ext_remap.get(n.ext_id as usize).copied().unwrap_or(0);
                nodes.push(n);
            }

            root_child_ids.push(NodeId(node_base));
        }

        // Sort root's volumes by allocated_size descending
        root_child_ids.sort_unstable_by(|&a, &b| {
            nodes[b.index()]
                .allocated_size
                .cmp(&nodes[a.index()].allocated_size)
        });
        for (i, cid) in root_child_ids.into_iter().enumerate() {
            children_index[i] = cid;
        }

        nodes[0].logical_size = sum_logical;
        nodes[0].allocated_size = sum_allocated;
        nodes[0].file_count = sum_files;
        nodes[0].dir_count = sum_dirs;

        DiskTree {
            root_path: label,
            volume_metrics: if has_vol { Some(total_vol) } else { None },
            scan_engine: if any_mft {
                ScanEngineKind::NtfsMft
            } else {
                ScanEngineKind::ParallelWalk
            },
            scan_duration_ms: sum_duration,
            timings: ScanTimings::default(),
            nodes,
            names,
            children_index,
            extensions,
            hardlink_dedup_count: sum_hardlink_count,
            hardlink_dedup_bytes: sum_hardlink_bytes,
            system_reserved_bytes: sum_reserved,
        }
    }
}

pub struct DiskTreeBuilder {
    root_path: String,
    scan_engine: ScanEngineKind,
    volume_metrics: Option<VolumeMetrics>,
    nodes: Vec<Node>,
    names: String,
    extensions: Vec<String>,
    ext_map: HashMap<String, u16>,
    hardlink_dedup_count: u64,
    hardlink_dedup_bytes: u64,
}

impl DiskTreeBuilder {
    pub fn new(
        root_path: impl Into<String>,
        scan_engine: ScanEngineKind,
        estimated_nodes: usize,
    ) -> Self {
        let root_path = root_path.into();
        let mut names = String::with_capacity(estimated_nodes.saturating_mul(20));
        let root_name_len = root_path.len().min(u16::MAX as usize) as u16;
        names.push_str(&root_path[..root_name_len as usize]);

        let mut nodes = Vec::with_capacity(estimated_nodes.max(16));
        nodes.push(Node {
            parent: NodeId::NONE,
            children_start: 0,
            children_len: 0,
            name_offset: 0,
            name_len: root_name_len,
            ext_id: 0,
            flags: NodeFlags::IS_DIR,
            category: FileCategory::Directory,
            logical_size: 0,
            allocated_size: 0,
            file_count: 0,
            dir_count: 0,
            modified_ts: 0,
            mft_record: 5,
        });

        let mut ext_map = HashMap::with_capacity(256);
        ext_map.insert(String::new(), 0);
        let extensions = vec![String::new()];

        Self {
            root_path,
            scan_engine,
            volume_metrics: None,
            nodes,
            names,
            extensions,
            ext_map,
            hardlink_dedup_count: 0,
            hardlink_dedup_bytes: 0,
        }
    }

    pub fn set_volume_metrics(&mut self, metrics: VolumeMetrics) {
        self.volume_metrics = Some(metrics);
    }

    pub fn record_hardlink_dedup(&mut self, bytes: u64) {
        self.hardlink_dedup_count += 1;
        self.hardlink_dedup_bytes = self.hardlink_dedup_bytes.saturating_add(bytes);
    }

    fn intern_extension(&mut self, name: &str, is_dir: bool) -> (u16, FileCategory) {
        if is_dir {
            return (0, FileCategory::Directory);
        }
        let bytes = name.as_bytes();
        let Some(dot) = bytes.iter().rposition(|&b| b == b'.') else {
            return (0, FileCategory::Other);
        };
        let ext_len = bytes.len().saturating_sub(dot + 1);
        if dot == 0 || ext_len == 0 || ext_len > 16 {
            return (0, FileCategory::Other);
        }
        let raw_ext = &bytes[dot + 1..];
        let mut buf = [0u8; 16];
        for (i, &b) in raw_ext.iter().enumerate() {
            if !b.is_ascii() {
                return (0, FileCategory::Other);
            }
            buf[i] = b.to_ascii_lowercase();
        }
        // Safe because every byte in buf[..ext_len] is ASCII
        let lower = unsafe { std::str::from_utf8_unchecked(&buf[..ext_len]) };
        let cat = FileCategory::from_extension(lower);
        if let Some(&id) = self.ext_map.get(lower) {
            return (id, cat);
        }
        if self.extensions.len() < u16::MAX as usize {
            let id = self.extensions.len() as u16;
            let owned = lower.to_owned();
            self.extensions.push(owned.clone());
            self.ext_map.insert(owned, id);
            (id, cat)
        } else {
            (0, cat)
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_node(
        &mut self,
        parent: NodeId,
        name: &str,
        logical_size: u64,
        allocated_size: u64,
        modified_ts: i64,
        flags: NodeFlags,
        mft_record: u64,
    ) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        let name_offset = self.names.len() as u32;
        let truncated = if name.len() > u16::MAX as usize {
            &name[..u16::MAX as usize]
        } else {
            name
        };
        self.names.push_str(truncated);
        let name_len = truncated.len() as u16;

        let is_dir = flags.contains(NodeFlags::IS_DIR);
        let (ext_id, mut category) = self.intern_extension(truncated, is_dir);
        if flags.contains(NodeFlags::IS_VIRTUAL_SYSTEM) {
            category = FileCategory::System;
        }

        self.nodes.push(Node {
            parent,
            children_start: 0,
            children_len: 0,
            name_offset,
            name_len,
            ext_id,
            flags,
            category,
            logical_size,
            allocated_size,
            file_count: 0,
            dir_count: 0,
            modified_ts,
            mft_record,
        });
        id
    }

    pub fn set_parent(&mut self, id: NodeId, parent: NodeId) {
        self.nodes[id.index()].parent = parent;
    }

    pub fn finalize(
        self,
        scan_duration_ms: u64,
        reconcile_volume_reserved: bool,
    ) -> DiskTree {
        self.finalize_with_timings(scan_duration_ms, ScanTimings::default(), reconcile_volume_reserved)
    }

    pub fn finalize_with_timings(
        mut self,
        scan_duration_ms: u64,
        mut timings: ScanTimings,
        reconcile_volume_reserved: bool,
    ) -> DiskTree {
        let fin_start = std::time::Instant::now();
        let n_count = self.nodes.len();

        // 1. Count children per parent
        let mut child_counts = vec![0u32; n_count];
        for i in 1..n_count {
            let p = self.nodes[i].parent;
            if !p.is_none() && p.index() < n_count {
                child_counts[p.index()] += 1;
            }
        }

        // 2. Prefix sum to allocate flat children_index slices
        let mut total_edges = 0u32;
        for i in 0..n_count {
            self.nodes[i].children_start = total_edges;
            self.nodes[i].children_len = child_counts[i];
            total_edges += child_counts[i];
        }

        let mut children_index = vec![NodeId::NONE; total_edges as usize];
        let mut write_cursors = vec![0u32; n_count];
        for i in 0..n_count {
            write_cursors[i] = self.nodes[i].children_start;
        }
        for i in 1..n_count {
            let p = self.nodes[i].parent;
            if !p.is_none() && p.index() < n_count {
                let pos = write_cursors[p.index()] as usize;
                children_index[pos] = NodeId(i as u32);
                write_cursors[p.index()] += 1;
            }
        }

        // 3. Iterative post-order traversal from ROOT to aggregate sizes bottom-up
        let mut order = Vec::with_capacity(n_count);
        let mut stack = Vec::with_capacity(1024);
        stack.push(NodeId::ROOT);
        let mut visited = vec![false; n_count];
        visited[0] = true;

        while let Some(u) = stack.pop() {
            order.push(u);
            let start = self.nodes[u.index()].children_start as usize;
            let len = self.nodes[u.index()].children_len as usize;
            for &child in &children_index[start..start + len] {
                if !visited[child.index()] {
                    visited[child.index()] = true;
                    if self.nodes[child.index()].is_dir() {
                        stack.push(child);
                    }
                }
            }
        }

        for &u in order.iter().rev() {
            let start = self.nodes[u.index()].children_start as usize;
            let len = self.nodes[u.index()].children_len as usize;
            let mut sum_logical = 0u64;
            let mut sum_allocated = 0u64;
            let mut sum_files = 0u32;
            let mut sum_dirs = 0u32;

            for &child in &children_index[start..start + len] {
                let cn = &self.nodes[child.index()];
                if cn.is_dir() {
                    sum_logical = sum_logical.saturating_add(cn.logical_size);
                    sum_allocated = sum_allocated.saturating_add(cn.allocated_size);
                    sum_files = sum_files.saturating_add(cn.file_count);
                    sum_dirs = sum_dirs.saturating_add(cn.dir_count).saturating_add(1);
                } else {
                    // Hardlink aliases do not add to allocated/logical totals again so the volume stays accurate.
                    if !cn.flags.contains(NodeFlags::IS_HARDLINK_ALIAS) {
                        sum_logical = sum_logical.saturating_add(cn.logical_size);
                        sum_allocated = sum_allocated.saturating_add(cn.allocated_size);
                    }
                    sum_files = sum_files.saturating_add(1);
                }
            }

            let node = &mut self.nodes[u.index()];
            node.logical_size = sum_logical;
            node.allocated_size = sum_allocated;
            node.file_count = sum_files;
            node.dir_count = sum_dirs;
        }

        // 4. Optional volume-level reconciliation: add "[系统保留 / 元数据]" node if scanning a full volume
        let mut system_reserved_bytes = 0u64;
        if reconcile_volume_reserved {
            if let Some(metrics) = self.volume_metrics {
                let scanned = self.nodes[0].allocated_size;
                if metrics.used_bytes > scanned {
                    system_reserved_bytes = metrics.used_bytes - scanned;
                    // Only create a virtual node if difference is >= 1 MB
                    if system_reserved_bytes >= 1024 * 1024 {
                        let reserved_id = self.add_node(
                            NodeId::ROOT,
                            "[系统占用空间]",
                            system_reserved_bytes,
                            system_reserved_bytes,
                            0,
                            NodeFlags::IS_VIRTUAL_SYSTEM | NodeFlags::IS_SYSTEM,
                            0,
                        );
                        // Rebuild ROOT's slice at the end of children_index so ROOT includes reserved_id
                        let old_start = self.nodes[0].children_start as usize;
                        let old_len = self.nodes[0].children_len as usize;
                        let new_start = children_index.len() as u32;
                        let mut root_children = Vec::with_capacity(old_len + 1);
                        root_children.extend_from_slice(&children_index[old_start..old_start + old_len]);
                        root_children.push(reserved_id);
                        children_index.extend_from_slice(&root_children);

                        self.nodes[0].children_start = new_start;
                        self.nodes[0].children_len = root_children.len() as u32;
                        self.nodes[0].allocated_size =
                            self.nodes[0].allocated_size.saturating_add(system_reserved_bytes);
                        self.nodes[0].logical_size =
                            self.nodes[0].logical_size.saturating_add(system_reserved_bytes);
                    }
                }
            }
        }

        // 5. Sort every directory's children by allocated_size descending (tie-break logical_size)
        let nodes_ref = &self.nodes;
        for i in 0..nodes_ref.len() {
            if !nodes_ref[i].is_dir() {
                continue;
            }
            let start = nodes_ref[i].children_start as usize;
            let len = nodes_ref[i].children_len as usize;
            if len > 1 {
                children_index[start..start + len].sort_unstable_by(|&a, &b| {
                    let na = &nodes_ref[a.index()];
                    let nb = &nodes_ref[b.index()];
                    nb.size(SizeMode::Allocated)
                        .cmp(&na.size(SizeMode::Allocated))
                        .then_with(|| nb.logical_size.cmp(&na.logical_size))
                });
            }
        }

        timings.finalize_ms = fin_start.elapsed().as_millis() as u64;

        DiskTree {
            root_path: self.root_path,
            volume_metrics: self.volume_metrics,
            scan_engine: self.scan_engine,
            scan_duration_ms,
            timings,
            nodes: self.nodes,
            names: self.names,
            children_index,
            extensions: self.extensions,
            hardlink_dedup_count: self.hardlink_dedup_count,
            hardlink_dedup_bytes: self.hardlink_dedup_bytes,
            system_reserved_bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::treemap::{Rect, compute_squarified_layout};

    #[test]
    fn hardlink_dedup_and_volume_reconciliation() {
        let mut b = DiskTreeBuilder::new("C:\\", ScanEngineKind::NtfsMft, 16);
        b.set_volume_metrics(VolumeMetrics {
            total_bytes: 100 * 1024 * 1024,
            used_bytes: 50 * 1024 * 1024,
            free_bytes: 50 * 1024 * 1024,
        });

        let dir_a = b.add_node(NodeId::ROOT, "DirA", 0, 0, 0, NodeFlags::IS_DIR, 100);
        let dir_b = b.add_node(NodeId::ROOT, "DirB", 0, 0, 0, NodeFlags::IS_DIR, 101);

        // 20 MB primary hardlink in DirA, alias in DirB
        let twenty_mb = 20 * 1024 * 1024;
        b.add_node(
            dir_a,
            "shared.dll",
            twenty_mb,
            twenty_mb,
            0,
            NodeFlags::IS_HARDLINK_PRIMARY,
            200,
        );
        b.record_hardlink_dedup(twenty_mb);
        b.add_node(
            dir_b,
            "shared.dll",
            twenty_mb,
            twenty_mb,
            0,
            NodeFlags::IS_HARDLINK_ALIAS,
            200,
        );

        let tree = b.finalize(12, true);
        let root = tree.node(tree.root());
        // 20 MB real file + 30 MB reconciled system reserved = 50 MB total volume used
        assert_eq!(root.allocated_size, 50 * 1024 * 1024);
        assert_eq!(tree.system_reserved_bytes, 30 * 1024 * 1024);
        assert_eq!(tree.hardlink_dedup_count, 1);
        assert_eq!(tree.hardlink_dedup_bytes, twenty_mb);

        let layout = compute_squarified_layout(
            &tree,
            tree.root(),
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 600.0,
            },
            SizeMode::Allocated,
            4.0,
        );
        assert_eq!(layout.len(), 2); // [系统保留 / 元数据] (30MB) + DirA (20MB); DirB has 0 allocated
    }
}
