pub mod analytics;
pub mod filter;
pub mod format;
pub mod node;
pub mod progress;
pub mod tree;
pub mod treemap;

pub use analytics::{
    AgeBucketStat, DuplicateCopy, DuplicateGroup, DuplicateReport, ExtensionStat, GitRepoGroup,
    WorktreeEntry, WorktreeReport, analyze_git_worktrees, compute_age_stats,
    compute_extension_stats, find_large_duplicates, format_relative_age,
};
pub use filter::FilterQuery;
pub use format::format_bytes;
pub use node::{FileCategory, Node, NodeFlags, NodeId, SizeMode};
pub use progress::{ProgressSnapshot, ScanPhase, ScanProgress};
pub use tree::{DiskTree, DiskTreeBuilder, ScanEngineKind, ScanTimings, VolumeMetrics};
pub use treemap::{
    NestedTreemapConfig, Rect, TreemapItem, compute_nested_treemap, compute_squarified_layout,
};
