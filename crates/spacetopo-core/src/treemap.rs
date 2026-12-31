use crate::filter::FilterQuery;
use crate::node::{NodeId, SizeMode};
use crate::tree::DiskTree;

#[derive(Debug, Clone, Copy)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    #[inline]
    pub fn area(self) -> f32 {
        (self.w.max(0.0)) * (self.h.max(0.0))
    }

    #[inline]
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TreemapItem {
    pub node_id: NodeId,
    pub rect: Rect,
    pub depth: u8,
    pub branch_index: u8,
    pub has_header: bool,
    pub is_dir: bool,
    pub filter_match: bool,
    /// When > 0, this item represents an aggregated group of tiny sibling items under `node_id` (the parent dir).
    pub aggregate_count: u32,
    pub aggregate_bytes: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct NestedTreemapConfig {
    pub max_depth: u8,
    pub header_height: f32,
    pub padding: f32,
    pub min_dir_w: f32,
    pub min_dir_h: f32,
    pub min_pixel_area: f32,
    pub max_items: usize,
}

impl Default for NestedTreemapConfig {
    fn default() -> Self {
        Self {
            max_depth: 3,
            header_height: 20.0,
            padding: 3.0,
            min_dir_w: 64.0,
            min_dir_h: 44.0,
            min_pixel_area: 180.0, // Merge tiny cluttered boxes into a clean aggregate tile
            max_items: 2600,
        }
    }
}

/// Computes a multi-level nested squarified treemap with branch color indices,
/// filter highlight flags, and clean LOD aggregation for tiny files.
pub fn compute_nested_treemap(
    tree: &DiskTree,
    root: NodeId,
    bounds: Rect,
    size_mode: SizeMode,
    filter: Option<&FilterQuery>,
    cfg: NestedTreemapConfig,
) -> Vec<TreemapItem> {
    let mut out = Vec::with_capacity(512);
    layout_recursive(tree, root, bounds, 0, 0, size_mode, filter, cfg, &mut out);
    out
}

#[allow(clippy::too_many_arguments)]
fn layout_recursive(
    tree: &DiskTree,
    parent: NodeId,
    bounds: Rect,
    depth: u8,
    inherited_branch: u8,
    size_mode: SizeMode,
    filter: Option<&FilterQuery>,
    cfg: NestedTreemapConfig,
    out: &mut Vec<TreemapItem>,
) {
    if out.len() >= cfg.max_items || bounds.w <= 2.0 || bounds.h <= 2.0 {
        return;
    }

    let level_items = compute_level_items(
        tree,
        parent,
        bounds,
        depth,
        inherited_branch,
        size_mode,
        filter,
        cfg,
    );

    for item in level_items {
        if out.len() >= cfg.max_items {
            break;
        }
        if item.aggregate_count > 0 {
            out.push(item);
            continue;
        }

        let node = tree.node(item.node_id);
        let can_nest = node.is_dir()
            && depth + 1 < cfg.max_depth
            && item.rect.w >= cfg.min_dir_w
            && item.rect.h >= cfg.min_dir_h
            && !tree.children(item.node_id).is_empty();

        let mut pushed = item;
        pushed.has_header = can_nest;
        out.push(pushed);

        if can_nest {
            let inner = Rect {
                x: item.rect.x + cfg.padding,
                y: item.rect.y + cfg.header_height,
                w: (item.rect.w - cfg.padding * 2.0).max(0.0),
                h: (item.rect.h - cfg.header_height - cfg.padding).max(0.0),
            };
            if inner.w >= 14.0 && inner.h >= 14.0 {
                layout_recursive(
                    tree,
                    item.node_id,
                    inner,
                    depth + 1,
                    item.branch_index,
                    size_mode,
                    filter,
                    cfg,
                    out,
                );
            }
        }
    }
}

/// Computes a single-level squarified treemap layout for the direct children of `parent`.
pub fn compute_squarified_layout(
    tree: &DiskTree,
    parent: NodeId,
    bounds: Rect,
    size_mode: SizeMode,
    min_pixel_area: f32,
) -> Vec<TreemapItem> {
    let cfg = NestedTreemapConfig {
        min_pixel_area,
        ..Default::default()
    };
    compute_level_items(tree, parent, bounds, 0, 0, size_mode, None, cfg)
}

#[derive(Clone, Copy)]
struct WeightedEntry {
    node_id: NodeId,
    area: f64,
    branch_index: u8,
    filter_match: bool,
    aggregate_count: u32,
    aggregate_bytes: u64,
}

#[allow(clippy::too_many_arguments)]
fn compute_level_items(
    tree: &DiskTree,
    parent: NodeId,
    bounds: Rect,
    depth: u8,
    inherited_branch: u8,
    size_mode: SizeMode,
    filter: Option<&FilterQuery>,
    cfg: NestedTreemapConfig,
) -> Vec<TreemapItem> {
    let children = tree.children(parent);
    if children.is_empty() || bounds.w <= 1.0 || bounds.h <= 1.0 {
        return Vec::new();
    }

    let active_filter = filter.filter(|f| !f.is_empty());

    let mut weighted: Vec<(NodeId, u64, bool)> = children
        .iter()
        .filter_map(|&cid| {
            let node = tree.node(cid);
            let sz = node.size(size_mode);
            if sz == 0 {
                return None;
            }
            let matched = match active_filter {
                Some(f) => f.matches(tree, cid, size_mode),
                None => true,
            };
            Some((cid, sz, matched))
        })
        .collect();

    if weighted.is_empty() {
        return Vec::new();
    }

    if size_mode == SizeMode::Logical {
        weighted.sort_unstable_by(|a, b| b.1.cmp(&a.1));
    }

    let total_weight: f64 = weighted.iter().map(|(_, w, _)| *w as f64).sum();
    if total_weight <= 0.0 {
        return Vec::new();
    }

    let scale = (bounds.w as f64 * bounds.h as f64) / total_weight;
    // Cap individual siblings per level to avoid dense unreadable grids (like go-build caches)
    let max_visible_siblings = if depth == 0 { 48 } else { 24 };

    let mut entries: Vec<WeightedEntry> = Vec::with_capacity(weighted.len().min(max_visible_siblings + 1));
    let mut agg_count = 0u32;
    let mut agg_bytes = 0u64;
    let mut agg_area = 0.0f64;

    for (idx, (id, sz, matched)) in weighted.into_iter().enumerate() {
        let area = (sz as f64) * scale;
        let branch = if depth == 0 {
            (idx % 8) as u8
        } else {
            inherited_branch
        };

        if entries.len() < max_visible_siblings && area >= cfg.min_pixel_area as f64 {
            entries.push(WeightedEntry {
                node_id: id,
                area,
                branch_index: branch,
                filter_match: matched,
                aggregate_count: 0,
                aggregate_bytes: 0,
            });
        } else {
            agg_count = agg_count.saturating_add(1);
            agg_bytes = agg_bytes.saturating_add(sz);
            agg_area += area;
        }
    }

    if agg_count > 0 && agg_area >= 48.0 {
        entries.push(WeightedEntry {
            node_id: parent,
            area: agg_area,
            branch_index: inherited_branch,
            filter_match: active_filter.is_none(),
            aggregate_count: agg_count,
            aggregate_bytes: agg_bytes,
        });
    }

    if entries.is_empty() {
        return Vec::new();
    }

    // Re-normalize areas if tiny tail was dropped so tiles fill bounds cleanly
    let sum_kept: f64 = entries.iter().map(|e| e.area).sum();
    if sum_kept > 0.0 {
        let norm = (bounds.w as f64 * bounds.h as f64) / sum_kept;
        for e in &mut entries {
            e.area *= norm;
        }
    }

    let mut result = Vec::with_capacity(entries.len());
    let mut rem = bounds;
    let mut idx = 0;

    while idx < entries.len() && rem.w > 0.5 && rem.h > 0.5 {
        let short_side = (rem.w.min(rem.h)) as f64;
        let mut row_end = idx + 1;
        let mut row_sum = entries[idx].area;
        let mut best_worst = worst_aspect(&entries[idx..row_end], row_sum, short_side);

        while row_end < entries.len() {
            let next_sum = row_sum + entries[row_end].area;
            let next_worst = worst_aspect(&entries[idx..=row_end], next_sum, short_side);
            if next_worst <= best_worst {
                row_sum = next_sum;
                best_worst = next_worst;
                row_end += 1;
            } else {
                break;
            }
        }

        let horizontal_split = rem.w >= rem.h;
        if horizontal_split {
            let col_w = (row_sum / rem.h as f64) as f32;
            let mut cur_y = rem.y;
            for e in &entries[idx..row_end] {
                let item_h = if col_w > 0.0 {
                    (e.area / col_w as f64) as f32
                } else {
                    0.0
                };
                let w = col_w.min(rem.w);
                let h = item_h.min(rem.y + rem.h - cur_y);
                if w >= 2.0 && h >= 2.0 {
                    result.push(TreemapItem {
                        node_id: e.node_id,
                        rect: Rect {
                            x: rem.x,
                            y: cur_y,
                            w,
                            h,
                        },
                        depth,
                        branch_index: e.branch_index,
                        has_header: false,
                        is_dir: e.aggregate_count == 0 && tree.node(e.node_id).is_dir(),
                        filter_match: e.filter_match,
                        aggregate_count: e.aggregate_count,
                        aggregate_bytes: e.aggregate_bytes,
                    });
                }
                cur_y += item_h;
            }
            rem.x += col_w;
            rem.w = (rem.w - col_w).max(0.0);
        } else {
            let row_h = (row_sum / rem.w as f64) as f32;
            let mut cur_x = rem.x;
            for e in &entries[idx..row_end] {
                let item_w = if row_h > 0.0 {
                    (e.area / row_h as f64) as f32
                } else {
                    0.0
                };
                let w = item_w.min(rem.x + rem.w - cur_x);
                let h = row_h.min(rem.h);
                if w >= 2.0 && h >= 2.0 {
                    result.push(TreemapItem {
                        node_id: e.node_id,
                        rect: Rect {
                            x: cur_x,
                            y: rem.y,
                            w,
                            h,
                        },
                        depth,
                        branch_index: e.branch_index,
                        has_header: false,
                        is_dir: e.aggregate_count == 0 && tree.node(e.node_id).is_dir(),
                        filter_match: e.filter_match,
                        aggregate_count: e.aggregate_count,
                        aggregate_bytes: e.aggregate_bytes,
                    });
                }
                cur_x += item_w;
            }
            rem.y += row_h;
            rem.h = (rem.h - row_h).max(0.0);
        }

        idx = row_end;
    }

    result
}

fn worst_aspect(row: &[WeightedEntry], sum: f64, short_side: f64) -> f64 {
    if row.is_empty() || sum <= 0.0 || short_side <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = sum * sum;
    let w2 = short_side * short_side;
    let max_a = row[0].area;
    let min_a = row[row.len() - 1].area.max(1e-6);
    ((w2 * max_a) / s2).max(s2 / (w2 * min_a))
}
