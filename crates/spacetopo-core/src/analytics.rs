use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rayon::prelude::*;

use crate::node::{NodeFlags, NodeId, SizeMode};
use crate::tree::DiskTree;

#[derive(Debug, Clone)]
pub struct ExtensionStat {
    pub ext: String,
    pub bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct AgeBucketStat {
    pub label: &'static str,
    pub query: &'static str,
    pub bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Clone)]
pub struct WorktreeEntry {
    pub node_id: NodeId, // NodeId::NONE if located on another unscanned volume
    pub name: String,
    pub path: String,
    pub branch: String,
    pub agent_tag: Option<&'static str>,
    pub total_bytes: u64,
    pub cache_bytes: u64,
    pub last_modified_ts: i64,
    pub cross_disk: bool,
}

#[derive(Debug, Clone)]
pub struct DuplicateCopy {
    pub node_id: NodeId,
    pub path: String,
    pub modified_ts: i64,
    pub suggested_keep: bool,
}

#[derive(Debug, Clone)]
pub struct DuplicateGroup {
    pub name: String,
    pub hash_short: String,
    pub unit_bytes: u64,
    pub copies: Vec<DuplicateCopy>,
}

impl DuplicateGroup {
    pub fn wasted_bytes(&self) -> u64 {
        self.unit_bytes
            .saturating_mul(self.copies.len().saturating_sub(1) as u64)
    }
}

#[derive(Debug, Clone, Default)]
pub struct DuplicateReport {
    pub min_bytes: u64,
    pub groups: Vec<DuplicateGroup>,
    pub total_files: usize,
    pub total_wasted_bytes: u64,
    pub elapsed_ms: u64,
    pub excluded_worktree_files: usize,
    pub excluded_worktree_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct GitRepoGroup {
    pub repo_name: String,
    pub main_path: String,
    pub main_node: Option<NodeId>,
    pub main_bytes: u64,
    pub main_cache_bytes: u64,
    pub main_cache_nodes: Vec<NodeId>,
    pub main_last_modified_ts: i64,
    pub worktrees: Vec<WorktreeEntry>,
    pub worktree_total_bytes: u64,
    pub worktree_cache_bytes: u64,
}

impl GitRepoGroup {
    pub fn combined_bytes(&self) -> u64 {
        self.main_bytes.saturating_add(self.worktree_total_bytes)
    }
}

#[derive(Debug, Clone, Default)]
pub struct WorktreeReport {
    pub repos: Vec<GitRepoGroup>,
    pub total_repo_count: usize,
    pub repos_with_worktrees: usize,
    pub total_worktree_count: usize,
    pub total_main_bytes: u64,
    pub total_worktree_bytes: u64,
    pub total_worktree_cache_bytes: u64,
}

const BUILD_CACHE_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".venv",
    "venv",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".turbo",
    ".gradle",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    "obj",
    "bin",
    ".cargo-target",
];

/// Computes top file extensions by bytes inside `root` subtree.
pub fn compute_extension_stats(
    tree: &DiskTree,
    root: NodeId,
    mode: SizeMode,
    limit: usize,
) -> Vec<ExtensionStat> {
    let mut totals: Vec<(u64, u64)> = vec![(0, 0); tree.extensions.len()];
    let mut stack = Vec::with_capacity(256);
    stack.push(root);

    while let Some(dir) = stack.pop() {
        for &cid in tree.children(dir) {
            let n = tree.node(cid);
            if n.is_dir() {
                stack.push(cid);
            } else {
                if n.flags.contains(NodeFlags::IS_VIRTUAL_SYSTEM) {
                    continue;
                }
                let sz = n.size(mode);
                if sz == 0 {
                    continue;
                }
                let idx = (n.ext_id as usize).min(totals.len().saturating_sub(1));
                totals[idx].0 = totals[idx].0.saturating_add(sz);
                totals[idx].1 += 1;
            }
        }
    }

    let mut out: Vec<ExtensionStat> = totals
        .into_iter()
        .enumerate()
        .filter_map(|(idx, (bytes, count))| {
            if bytes == 0 {
                return None;
            }
            let ext = tree
                .extensions
                .get(idx)
                .map(|s| {
                    if s.is_empty() {
                        "(无扩展名)".to_string()
                    } else {
                        format!(".{s}")
                    }
                })
                .unwrap_or_else(|| "(其他)".to_string());
            Some(ExtensionStat {
                ext,
                bytes,
                file_count: count,
            })
        })
        .collect();

    out.sort_unstable_by(|a, b| b.bytes.cmp(&a.bytes));
    out.truncate(limit);
    out
}

/// Computes file age distribution in 4 buckets: <=7d, 7d..30d, 30d..180d, >1y (plus 180d..365d).
pub fn compute_age_stats(tree: &DiskTree, root: NodeId, mode: SizeMode) -> Vec<AgeBucketStat> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let d7 = 7 * 86400;
    let d30 = 30 * 86400;
    let d180 = 180 * 86400;
    let d365 = 365 * 86400;

    let mut buckets = [
        AgeBucketStat {
            label: "7 天内活跃",
            query: "",
            bytes: 0,
            file_count: 0,
        },
        AgeBucketStat {
            label: "7 ~ 30 天",
            query: "age:>7d",
            bytes: 0,
            file_count: 0,
        },
        AgeBucketStat {
            label: "1 ~ 6 个月",
            query: "age:>30d",
            bytes: 0,
            file_count: 0,
        },
        AgeBucketStat {
            label: "6 ~ 12 个月",
            query: "age:>180d",
            bytes: 0,
            file_count: 0,
        },
        AgeBucketStat {
            label: "1 年以上未动",
            query: "age:>365d",
            bytes: 0,
            file_count: 0,
        },
    ];

    let mut stack = Vec::with_capacity(256);
    stack.push(root);

    while let Some(dir) = stack.pop() {
        for &cid in tree.children(dir) {
            let n = tree.node(cid);
            if n.is_dir() {
                stack.push(cid);
            } else {
                if n.flags.contains(NodeFlags::IS_VIRTUAL_SYSTEM) {
                    continue;
                }
                let sz = n.size(mode);
                if sz == 0 || n.modified_ts <= 0 {
                    continue;
                }
                let age = now.saturating_sub(n.modified_ts);
                let bi = if age <= d7 {
                    0
                } else if age <= d30 {
                    1
                } else if age <= d180 {
                    2
                } else if age <= d365 {
                    3
                } else {
                    4
                };
                buckets[bi].bytes = buckets[bi].bytes.saturating_add(sz);
                buckets[bi].file_count += 1;
            }
        }
    }

    buckets.to_vec()
}

/// Scans the in-memory `DiskTree` for all Git repositories (`.git` dirs) and Git worktrees
/// (`.git` pointer files with `gitdir: .../worktrees/...`), grouping worktrees under their main repo.
pub fn analyze_git_worktrees(tree: &DiskTree, mode: SizeMode) -> WorktreeReport {
    // Map normalized main_repo_path (lowercase, forward slashes) -> GitRepoGroup
    let mut repo_map: HashMap<String, GitRepoGroup> = HashMap::new();
    let mut worktree_candidates: Vec<(NodeId, NodeId)> = Vec::new(); // (worktree_dir, dot_git_file)

    for idx in 1..tree.nodes.len() {
        let id = NodeId(idx as u32);
        let n = &tree.nodes[idx];
        if n.name_len != 4 || tree.node_name(id) != ".git" {
            continue;
        }
        let parent = n.parent;
        if parent.is_none() || parent == NodeId::ROOT {
            continue;
        }
        if n.is_dir() {
            let main_path = tree.full_path(parent);
            let norm = normalize_repo_key(&main_path);
            let main_bytes = tree.node(parent).size(mode);
            let (cache_bytes, cache_nodes) = collect_build_caches(tree, parent, mode);
            let last_mod = latest_mtime_shallow(tree, parent);
            let repo_name = tree.node_name(parent).to_string();

            repo_map.entry(norm).or_insert_with(|| GitRepoGroup {
                repo_name,
                main_path,
                main_node: Some(parent),
                main_bytes,
                main_cache_bytes: cache_bytes,
                main_cache_nodes: cache_nodes,
                main_last_modified_ts: last_mod,
                worktrees: Vec::new(),
                worktree_total_bytes: 0,
                worktree_cache_bytes: 0,
            });
        } else if n.logical_size > 0 && n.logical_size <= 4096 {
            worktree_candidates.push((parent, id));
        }
    }

    for (wt_dir, dot_git_file) in worktree_candidates {
        let git_file_path = tree.full_path(dot_git_file);
        let Ok(content) = fs::read_to_string(&git_file_path) else {
            continue;
        };
        let Some((main_repo_path, gitdir_abs)) = parse_worktree_gitdir(&content, &git_file_path)
        else {
            continue;
        };

        let wt_path = tree.full_path(wt_dir);
        let wt_name = tree.node_name(wt_dir).to_string();
        let total_bytes = tree.node(wt_dir).size(mode);
        let (cache_bytes, _cache_nodes) = collect_build_caches(tree, wt_dir, mode);
        let last_modified_ts = latest_mtime_shallow(tree, wt_dir);
        let branch = read_head_branch(&gitdir_abs);
        let agent_tag = detect_agent_tag(&wt_path);

        let norm_main = normalize_repo_key(&main_repo_path);
        let group = repo_map.entry(norm_main).or_insert_with(|| {
            let rname = Path::new(&main_repo_path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| main_repo_path.clone());
            GitRepoGroup {
                repo_name: rname,
                main_path: main_repo_path.clone(),
                main_node: None,
                main_bytes: 0,
                main_cache_bytes: 0,
                main_cache_nodes: Vec::new(),
                main_last_modified_ts: 0,
                worktrees: Vec::new(),
                worktree_total_bytes: 0,
                worktree_cache_bytes: 0,
            }
        });

        group.worktree_total_bytes = group.worktree_total_bytes.saturating_add(total_bytes);
        group.worktree_cache_bytes = group.worktree_cache_bytes.saturating_add(cache_bytes);
        group.worktrees.push(WorktreeEntry {
            node_id: wt_dir,
            name: wt_name,
            path: wt_path,
            branch,
            agent_tag,
            total_bytes,
            cache_bytes,
            last_modified_ts,
            cross_disk: false,
        });
    }

    // Reverse check: inspect `<main_repo>/.git/worktrees/*/gitdir` to discover cross-disk worktrees
    // that live on another volume not included in the current scan.
    for group in repo_map.values_mut() {
        let wt_meta_root = Path::new(&group.main_path).join(".git").join("worktrees");
        let Ok(entries) = fs::read_dir(&wt_meta_root) else {
            continue;
        };
        let known_paths: HashSet<String> = group
            .worktrees
            .iter()
            .map(|w| normalize_repo_key(&w.path))
            .collect();

        for ent in entries.flatten() {
            let meta_dir = ent.path();
            if !meta_dir.is_dir() {
                continue;
            }
            let gitdir_file = meta_dir.join("gitdir");
            let Ok(raw) = fs::read_to_string(&gitdir_file) else {
                continue;
            };
            let dot_git_str = raw.trim().replace('/', "\\");
            let wt_dir_path = Path::new(&dot_git_str)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| dot_git_str.clone());
            if wt_dir_path.is_empty() {
                continue;
            }
            let norm_wt = normalize_repo_key(&wt_dir_path);
            if known_paths.contains(&norm_wt) {
                continue;
            }
            // Only surface cross-disk worktrees that still exist on disk
            if !Path::new(&wt_dir_path).exists() {
                continue;
            }
            let wt_name = ent.file_name().to_string_lossy().into_owned();
            let branch = read_head_branch(&meta_dir.to_string_lossy());
            let agent_tag = detect_agent_tag(&wt_dir_path);
            group.worktrees.push(WorktreeEntry {
                node_id: NodeId::NONE,
                name: wt_name,
                path: wt_dir_path,
                branch,
                agent_tag,
                total_bytes: 0,
                cache_bytes: 0,
                last_modified_ts: 0,
                cross_disk: true,
            });
        }
    }

    let mut repos: Vec<GitRepoGroup> = repo_map.into_values().collect();
    let mut total_main_bytes = 0u64;
    let mut total_worktree_bytes = 0u64;
    let mut total_worktree_cache_bytes = 0u64;
    let mut repos_with_worktrees = 0usize;
    let mut total_worktree_count = 0usize;

    for r in &mut repos {
        r.worktrees
            .sort_unstable_by(|a, b| b.total_bytes.cmp(&a.total_bytes));
        total_main_bytes = total_main_bytes.saturating_add(r.main_bytes);
        total_worktree_bytes = total_worktree_bytes.saturating_add(r.worktree_total_bytes);
        total_worktree_cache_bytes =
            total_worktree_cache_bytes.saturating_add(r.worktree_cache_bytes);
        if !r.worktrees.is_empty() {
            repos_with_worktrees += 1;
            total_worktree_count += r.worktrees.len();
        }
    }

    // Sort: repos with worktrees first by worktree bytes desc, then by combined bytes desc
    repos.sort_unstable_by(|a, b| {
        b.worktree_total_bytes
            .cmp(&a.worktree_total_bytes)
            .then_with(|| b.combined_bytes().cmp(&a.combined_bytes()))
    });

    let total_repo_count = repos.len();
    WorktreeReport {
        repos,
        total_repo_count,
        repos_with_worktrees,
        total_worktree_count,
        total_main_bytes,
        total_worktree_bytes,
        total_worktree_cache_bytes,
    }
}

fn collect_build_caches(tree: &DiskTree, repo_dir: NodeId, mode: SizeMode) -> (u64, Vec<NodeId>) {
    let mut sum = 0u64;
    let mut found = Vec::new();
    // Search up to 3 levels deep inside the repo/worktree (covers monorepos like apps/*/node_modules or crates/*/target)
    let mut stack = vec![(repo_dir, 0u8)];
    while let Some((dir, depth)) = stack.pop() {
        for &cid in tree.children(dir) {
            let n = tree.node(cid);
            if !n.is_dir() {
                continue;
            }
            let name = tree.node_name(cid);
            if name == ".git" {
                continue;
            }
            if BUILD_CACHE_DIRS
                .iter()
                .any(|&c| name.eq_ignore_ascii_case(c))
            {
                let sz = n.size(mode);
                if sz > 0 {
                    sum = sum.saturating_add(sz);
                    found.push(cid);
                }
            } else if depth < 2 {
                stack.push((cid, depth + 1));
            }
        }
    }
    (sum, found)
}

fn latest_mtime_shallow(tree: &DiskTree, dir: NodeId) -> i64 {
    let mut latest = tree.node(dir).modified_ts;
    for &cid in tree.children(dir) {
        let name = tree.node_name(cid);
        if name == ".git" {
            continue;
        }
        let ts = tree.node(cid).modified_ts;
        if ts > latest {
            latest = ts;
        }
    }
    latest
}

fn parse_worktree_gitdir(content: &str, git_file_path: &str) -> Option<(String, String)> {
    let line = content.lines().next()?.trim();
    let raw_target = line.strip_prefix("gitdir:")?.trim();
    let unified = raw_target.replace('\\', "/");

    // Must be a git worktree pointer (contains `/.git/worktrees/`), not a git submodule (`/.git/modules/`)
    let marker = "/.git/worktrees/";
    let lower = unified.to_ascii_lowercase();
    let pos = lower.find(marker)?;

    // Resolve relative gitdir if needed
    let main_repo = if Path::new(raw_target).is_absolute() {
        unified[..pos].replace('/', "\\")
    } else {
        let base = Path::new(git_file_path).parent()?;
        let joined = base.join(raw_target);
        let s = joined.to_string_lossy().replace('\\', "/");
        let sl = s.to_ascii_lowercase();
        let p = sl.find(marker)?;
        s[..p].replace('/', "\\")
    };

    let gitdir_abs = if Path::new(raw_target).is_absolute() {
        raw_target.to_string()
    } else {
        Path::new(git_file_path)
            .parent()?
            .join(raw_target)
            .to_string_lossy()
            .into_owned()
    };

    Some((main_repo, gitdir_abs))
}

fn read_head_branch(gitdir: &str) -> String {
    let head_path = Path::new(gitdir).join("HEAD");
    let Ok(content) = fs::read_to_string(head_path) else {
        return "unknown".to_string();
    };
    let line = content.trim();
    if let Some(r) = line.strip_prefix("ref: refs/heads/") {
        r.to_string()
    } else if let Some(r) = line.strip_prefix("ref: ") {
        r.to_string()
    } else if line.len() >= 8 {
        format!("detached@{}", &line[..8])
    } else {
        "detached".to_string()
    }
}

fn detect_agent_tag(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase().replace('\\', "/");
    if lower.contains("/.codex/") || lower.contains("codex-worktree") {
        Some("Codex")
    } else if lower.contains("/.claude/") || lower.contains("claude-worktree") {
        Some("Claude")
    } else if lower.contains("/.gemini/") || lower.contains("antigravity") {
        Some("Antigravity")
    } else if lower.contains("/.cursor/") || lower.contains("cursor-worktree") {
        Some("Cursor")
    } else if lower.contains("/.worktrees/") || lower.contains("/worktrees/") {
        Some("Agent/WT")
    } else {
        None
    }
}

fn normalize_repo_key(p: &str) -> String {
    p.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

pub fn format_relative_age(ts: i64) -> String {
    if ts <= 0 {
        return "未知".to_string();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let diff = now.saturating_sub(ts);
    if diff < 3600 {
        format!("{} 分钟前", (diff / 60).max(1))
    } else if diff < 86400 {
        format!("{} 小时前", diff / 3600)
    } else if diff < 30 * 86400 {
        format!("{} 天前", diff / 86400)
    } else if diff < 365 * 86400 {
        format!("{} 个月前", diff / (30 * 86400))
    } else {
        format!("{} 年前", diff / (365 * 86400))
    }
}

/// Ultra-fast 3-stage duplicate finder with file-level Rayon parallelism:
/// - Stage 1: Exact logical_size grouping in RAM (< 30 ms).
/// - Stage 2: File-level parallel 5-point sampling (head, 25%, 50%, 75%, tail x 16 KB = 80 KB/file).
///            In `quick_mode`, this finishes in ~1s even for multi-GB videos/ISOs/models.
/// - Stage 3 (when `!quick_mode`): File-level parallel 1 MiB buffered streaming BLAKE3 full verification.
pub fn find_large_duplicates(
    tree: &DiskTree,
    min_bytes: u64,
    quick_mode: bool,
    excluded_dir_roots: &[NodeId],
    cancelled: Option<&AtomicBool>,
) -> DuplicateReport {
    let start = std::time::Instant::now();
    let is_cancelled = || cancelled.is_some_and(|c| c.load(Ordering::Relaxed));

    let excluded_set: HashSet<NodeId> = excluded_dir_roots
        .iter()
        .copied()
        .filter(|id| !id.is_none())
        .collect();
    let has_exclusions = !excluded_set.is_empty();
    let mut excluded_worktree_files = 0usize;
    let mut excluded_worktree_bytes = 0u64;

    // Stage 1: Group candidate files by exact logical_size
    let mut by_size: HashMap<u64, Vec<NodeId>> = HashMap::new();
    for idx in 1..tree.nodes.len() {
        let n = &tree.nodes[idx];
        if n.is_dir()
            || n.flags.contains(NodeFlags::IS_HARDLINK_ALIAS)
            || n.flags.contains(NodeFlags::IS_VIRTUAL_SYSTEM)
            || n.flags.contains(NodeFlags::IS_REPARSE_POINT)
        {
            continue;
        }
        if n.logical_size >= min_bytes {
            let id = NodeId(idx as u32);
            if has_exclusions && is_under_any_dir(tree, id, &excluded_set) {
                excluded_worktree_files += 1;
                excluded_worktree_bytes = excluded_worktree_bytes.saturating_add(n.logical_size);
                continue;
            }
            by_size.entry(n.logical_size).or_default().push(id);
        }
    }

    // Flatten all candidate files that share a size with at least 1 other file
    let flat_candidates: Vec<(u64, NodeId, String, i64)> = by_size
        .into_iter()
        .filter(|(_, ids)| ids.len() >= 2)
        .flat_map(|(sz, ids)| {
            ids.into_iter()
                .map(move |id| (sz, id, tree.full_path(id), tree.node(id).modified_ts))
        })
        .collect();

    if is_cancelled() || flat_candidates.is_empty() {
        return DuplicateReport {
            min_bytes,
            elapsed_ms: start.elapsed().as_millis() as u64,
            excluded_worktree_files,
            excluded_worktree_bytes,
            ..Default::default()
        };
    }

    // Stage 2: File-level parallel 5-point BLAKE3 sampling (80 KB max per file -> blazing fast!)
    let sampled: Vec<(u64, [u8; 32], NodeId, String, i64)> = flat_candidates
        .into_par_iter()
        .filter_map(|(sz, id, path, mtime)| {
            if is_cancelled() {
                return None;
            }
            let h = hash_five_point(&path, sz)?;
            Some((sz, h, id, path, mtime))
        })
        .collect();

    let mut by_sample: HashMap<(u64, [u8; 32]), Vec<(NodeId, String, i64)>> =
        HashMap::with_capacity(sampled.len() / 2 + 16);
    for (sz, h, id, path, mtime) in sampled {
        by_sample.entry((sz, h)).or_default().push((id, path, mtime));
    }

    let final_groups_map: HashMap<(u64, [u8; 32]), Vec<(NodeId, String, i64)>> = if quick_mode {
        by_sample.into_iter().filter(|(_, v)| v.len() >= 2).collect()
    } else {
        // Stage 3: File-level parallel full streaming BLAKE3 (1 MiB buffer) ONLY on sample matches
        let to_verify: Vec<(u64, NodeId, String, i64)> = by_sample
            .into_iter()
            .filter(|(_, v)| v.len() >= 2)
            .flat_map(|((sz, _), v)| {
                v.into_iter()
                    .map(move |(id, path, mtime)| (sz, id, path, mtime))
            })
            .collect();

        let verified: Vec<(u64, [u8; 32], NodeId, String, i64)> = to_verify
            .into_par_iter()
            .filter_map(|(sz, id, path, mtime)| {
                if is_cancelled() {
                    return None;
                }
                let h = hash_full_file(&path)?;
                Some((sz, h, id, path, mtime))
            })
            .collect();

        let mut by_full: HashMap<(u64, [u8; 32]), Vec<(NodeId, String, i64)>> =
            HashMap::with_capacity(verified.len() / 2 + 16);
        for (sz, h, id, path, mtime) in verified {
            by_full.entry((sz, h)).or_default().push((id, path, mtime));
        }
        by_full.into_iter().filter(|(_, v)| v.len() >= 2).collect()
    };

    let mut groups: Vec<DuplicateGroup> = final_groups_map
        .into_iter()
        .map(|((sz, hash), mut copies_raw)| {
            copies_raw.sort_unstable_by(|a, b| a.1.len().cmp(&b.1.len()).then_with(|| a.2.cmp(&b.2)));
            let rep_name = Path::new(&copies_raw[0].1)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| copies_raw[0].1.clone());
            let hash_short = format!(
                "{}:{:02x}{:02x}{:02x}{:02x}…{:02x}{:02x}",
                if quick_mode { "fast" } else { "full" },
                hash[0],
                hash[1],
                hash[2],
                hash[3],
                hash[30],
                hash[31]
            );
            let copies = copies_raw
                .into_iter()
                .enumerate()
                .map(|(i, (nid, path, mtime))| DuplicateCopy {
                    node_id: nid,
                    path,
                    modified_ts: mtime,
                    suggested_keep: i == 0,
                })
                .collect();
            DuplicateGroup {
                name: rep_name,
                hash_short,
                unit_bytes: sz,
                copies,
            }
        })
        .collect();

    groups.sort_unstable_by(|a, b| b.wasted_bytes().cmp(&a.wasted_bytes()));
    let total_files: usize = groups.iter().map(|g| g.copies.len()).sum();
    let total_wasted_bytes: u64 = groups.iter().map(|g| g.wasted_bytes()).sum();

    DuplicateReport {
        min_bytes,
        groups,
        total_files,
        total_wasted_bytes,
        elapsed_ms: start.elapsed().as_millis() as u64,
        excluded_worktree_files,
        excluded_worktree_bytes,
    }
}

fn is_under_any_dir(tree: &DiskTree, id: NodeId, roots: &HashSet<NodeId>) -> bool {
    let mut cur = tree.node(id).parent;
    let mut guard = 0u32;
    while !cur.is_none() && guard < 128 {
        if roots.contains(&cur) {
            return true;
        }
        if cur == NodeId::ROOT {
            break;
        }
        cur = tree.node(cur).parent;
        guard += 1;
    }
    false
}

fn hash_five_point(path: &str, file_size: u64) -> Option<[u8; 32]> {
    const CHUNK: usize = 16 * 1024;
    let mut f = File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; CHUNK];

    if file_size <= (CHUNK as u64) * 5 {
        // Small enough to hash completely in <= 5 reads
        loop {
            let n = f.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        return Some(*hasher.finalize().as_bytes());
    }

    let offsets = [
        0u64,
        file_size / 4,
        file_size / 2,
        (file_size / 4) * 3,
        file_size.saturating_sub(CHUNK as u64),
    ];
    for &off in &offsets {
        f.seek(SeekFrom::Start(off)).ok()?;
        let n = f.read(&mut buf).ok()?;
        hasher.update(&buf[..n]);
    }
    Some(*hasher.finalize().as_bytes())
}

fn hash_full_file(path: &str) -> Option<[u8; 32]> {
    let mut f = File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1024 * 1024]; // 1 MiB sequential read buffer
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(*hasher.finalize().as_bytes())
}
