#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod duplicates_view;
mod large_files_view;
mod radar_view;
mod theme;
mod treemap_view;
mod worktree_view;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    App, Bounds, ClipboardItem, Context, FocusHandle, KeyDownEvent, MouseButton,
    NavigationDirection, Pixels, Point, SharedString, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use gpui_platform::application;
use spacetopo_core::{
    AgeBucketStat, DiskTree, DuplicateReport, ExtensionStat, FilterQuery, NodeFlags, NodeId,
    ScanPhase, ScanProgress, SizeMode, WorktreeReport, analyze_git_worktrees, compute_age_stats,
    compute_extension_stats, find_large_duplicates, format_bytes,
};
use spacetopo_platform::{
    ScanError, ScanPreference, VolumeInfo, file_manager_name, has_elevated_access, is_macos,
    list_volumes, move_to_trash, request_elevated_access, reveal_in_file_manager,
    scan_multiple_with_progress, trash_name,
};

use crate::duplicates_view::{DuplicateAction, render_duplicates_page};
use crate::large_files_view::{LargeFilesAction, render_large_files_page};
use crate::radar_view::render_radar_canvas;
use crate::theme::{ColorMode, Theme};
use crate::treemap_view::{TreemapLayoutCache, render_treemap_canvas};
use crate::worktree_view::{WorktreeAction, build_clean_worktree_prompt, render_worktree_page};

#[derive(Debug, Clone, PartialEq, Eq)]
enum ViewMode {
    Dashboard,
    Scanning(String),
    Analyzer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnalyzerPage {
    Treemap,
    LargeFiles,
    Duplicates,
    Worktrees,
}

struct InsightsCache {
    cache_key: Option<String>,
    size_mode: SizeMode,
    extensions: Vec<ExtensionStat>,
    ages: Vec<AgeBucketStat>,
}

struct WorktreeCache {
    cache_key: Option<String>,
    size_mode: SizeMode,
    report: WorktreeReport,
}

#[derive(Debug, Clone, Copy)]
struct ContextMenuState {
    node_id: NodeId,
    position: Point<Pixels>,
}

struct TopFilesCache {
    cache_key: Option<String>,
    size_mode: SizeMode,
    filter_raw: String,
    matched_count: u64,
    matched_bytes: u64,
    items: Vec<NodeId>,
}

struct SpaceTopoApp {
    focus_handle: FocusHandle,
    theme: Theme,
    color_mode: ColorMode,
    view_mode: ViewMode,
    volumes: Vec<VolumeInfo>,
    elevated: bool,

    tree: Option<Arc<DiskTree>>,
    active_cache_key: Option<String>,
    scan_cache: HashMap<String, Arc<DiskTree>>,
    selected_volumes: HashSet<String>,
    current_root: NodeId,
    history_back: Vec<NodeId>,
    history_forward: Vec<NodeId>,

    hovered_node: Option<NodeId>,
    selected_node: Option<NodeId>,
    context_menu: Option<ContextMenuState>,
    analyzer_page: AnalyzerPage,
    show_dir_drawer: bool,
    lf_ext_filter: Option<String>,
    lf_age_filter: Option<&'static str>,
    top_files_cache: Option<TopFilesCache>,
    insights_cache: Option<InsightsCache>,
    worktree_cache: Option<WorktreeCache>,
    only_repos_with_worktrees: bool,
    wt_sort_by_worktree: bool,
    wt_active_repo: Option<String>,
    wt_selected_paths: HashSet<String>,

    dup_min_mb: u64,
    dup_quick_mode: bool,
    dup_exclude_worktrees: bool,
    dup_scanning: bool,
    dup_cancel: Option<Arc<AtomicBool>>,
    dup_report: Option<DuplicateReport>,
    dup_selected_nodes: HashSet<NodeId>,

    size_mode: SizeMode,
    treemap_depth: u8,
    depth_hud_until: Option<Instant>,

    filter_text: String,
    filter_query: FilterQuery,
    filter_editing: bool,

    collector: Vec<NodeId>,
    collector_expanded: bool,

    status_message: Option<String>,
    scan_progress: Option<Arc<ScanProgress>>,
    scan_started_at: Option<Instant>,
    layout_cache: Rc<RefCell<TreemapLayoutCache>>,
}

impl SpaceTopoApp {
    fn new(cx: &mut Context<Self>, auto_scan: Option<Vec<String>>) -> Self {
        let volumes = list_volumes();
        let selected_volumes: HashSet<String> =
            volumes.iter().map(|v| v.root_path.clone()).collect();
        let mut app = Self {
            focus_handle: cx.focus_handle(),
            theme: Theme::dark(),
            color_mode: ColorMode::SemanticCool,
            view_mode: ViewMode::Dashboard,
            volumes,
            elevated: has_elevated_access(),
            tree: None,
            active_cache_key: None,
            scan_cache: HashMap::new(),
            selected_volumes,
            current_root: NodeId::ROOT,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            hovered_node: None,
            selected_node: None,
            context_menu: None,
            analyzer_page: AnalyzerPage::Treemap,
            show_dir_drawer: false,
            lf_ext_filter: None,
            lf_age_filter: None,
            top_files_cache: None,
            insights_cache: None,
            worktree_cache: None,
            only_repos_with_worktrees: true,
            wt_sort_by_worktree: true,
            wt_active_repo: None,
            wt_selected_paths: HashSet::new(),
            dup_min_mb: 10,
            dup_quick_mode: true,
            dup_exclude_worktrees: true,
            dup_scanning: false,
            dup_cancel: None,
            dup_report: None,
            dup_selected_nodes: HashSet::new(),
            size_mode: SizeMode::Allocated,
            treemap_depth: 3,
            depth_hud_until: None,
            filter_text: String::new(),
            filter_query: FilterQuery::default(),
            filter_editing: false,
            collector: Vec::new(),
            collector_expanded: false,
            status_message: None,
            scan_progress: None,
            scan_started_at: None,
            layout_cache: Rc::new(RefCell::new(TreemapLayoutCache::default())),
        };
        if let Some(targets) = auto_scan {
            if !targets.is_empty() {
                app.start_scan_targets(targets, ScanPreference::Auto, true, cx);
            }
        }
        app
    }

    fn normalize_key(targets: &[String]) -> String {
        if targets.len() == 1 {
            targets[0].trim().trim_end_matches('\\').to_ascii_uppercase()
        } else {
            let mut parts: Vec<String> = targets
                .iter()
                .map(|t| t.trim().trim_end_matches('\\').to_ascii_uppercase())
                .collect();
            parts.sort();
            parts.join(" + ")
        }
    }

    fn open_cached_tree(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if let Some(cached) = self.scan_cache.get(key).cloned() {
            self.tree = Some(cached);
            self.active_cache_key = Some(key.to_string());
            self.current_root = NodeId::ROOT;
            self.history_back.clear();
            self.history_forward.clear();
            self.hovered_node = None;
            self.selected_node = None;
            self.context_menu = None;
            self.analyzer_page = AnalyzerPage::Treemap;
            self.top_files_cache = None;
            self.insights_cache = None;
            self.worktree_cache = None;
            self.wt_active_repo = None;
            self.wt_selected_paths.clear();
            self.dup_report = None;
            self.dup_selected_nodes.clear();
            self.collector.clear();
            self.collector_expanded = false;
            self.filter_text.clear();
            self.filter_query = FilterQuery::default();
            self.lf_ext_filter = None;
            self.lf_age_filter = None;
            self.view_mode = ViewMode::Analyzer;
            cx.notify();
            return true;
        }
        false
    }

    fn start_scan(&mut self, target: String, pref: ScanPreference, cx: &mut Context<Self>) {
        self.start_scan_targets(vec![target], pref, true, cx);
    }

    fn start_scan_targets(
        &mut self,
        targets: Vec<String>,
        pref: ScanPreference,
        force_rescan: bool,
        cx: &mut Context<Self>,
    ) {
        if targets.is_empty() {
            return;
        }
        let cache_key = Self::normalize_key(&targets);
        if !force_rescan && self.open_cached_tree(&cache_key, cx) {
            return;
        }

        let display_label = if targets.len() == 1 {
            targets[0].clone()
        } else {
            targets
                .iter()
                .map(|t| t.trim().trim_end_matches('\\'))
                .collect::<Vec<_>>()
                .join(" + ")
        };

        let progress = Arc::new(ScanProgress::new());
        self.view_mode = ViewMode::Scanning(display_label.clone());
        self.scan_progress = Some(progress.clone());
        self.scan_started_at = Some(Instant::now());
        self.status_message = None;
        self.hovered_node = None;
        self.selected_node = None;
        self.context_menu = None;
        self.top_files_cache = None;
        self.collector.clear();
        self.collector_expanded = false;
        self.filter_text.clear();
        self.filter_query = FilterQuery::default();
        self.lf_ext_filter = None;
        self.lf_age_filter = None;
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel();
        let bg_progress = progress.clone();
        let bg_targets = targets.clone();
        std::thread::spawn(move || {
            let res = scan_multiple_with_progress(&bg_targets, pref, Some(bg_progress));
            let _ = tx.send(res);
        });

        cx.spawn(async move |this, cx| {
            let result = loop {
                match rx.try_recv() {
                    Ok(res) => break res,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(16))
                            .await;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                }
            };

            let _ = this.update(cx, |app, cx| {
                app.scan_progress = None;
                app.scan_started_at = None;
                match result {
                    Ok(mut trees) => {
                        let final_tree = if trees.len() == 1 {
                            Arc::new(trees.remove(0).1)
                        } else {
                            let merged = DiskTree::merge_trees(
                                format!("全部已选 ({display_label})"),
                                trees.into_iter().map(|(_, t)| t).collect(),
                            );
                            Arc::new(merged)
                        };
                        app.scan_cache.insert(cache_key.clone(), final_tree.clone());
                        app.active_cache_key = Some(cache_key);
                        app.tree = Some(final_tree);
                        app.current_root = NodeId::ROOT;
                        app.history_back.clear();
                        app.history_forward.clear();
                        app.analyzer_page = AnalyzerPage::Treemap;
                        app.top_files_cache = None;
                        app.insights_cache = None;
                        app.worktree_cache = None;
                        app.wt_active_repo = None;
                        app.wt_selected_paths.clear();
                        app.dup_report = None;
                        app.dup_selected_nodes.clear();
                        app.view_mode = ViewMode::Analyzer;
                    }
                    Err(ScanError::Cancelled) => {
                        app.view_mode = ViewMode::Dashboard;
                        app.status_message = None;
                    }
                    Err(e) => {
                        app.view_mode = ViewMode::Dashboard;
                        app.status_message = Some(format!("扫描失败: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_depth_hud(&mut self, cx: &mut Context<Self>) {
        let deadline = Instant::now() + Duration::from_millis(1300);
        self.depth_hud_until = Some(deadline);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1350))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.depth_hud_until.is_some_and(|d| Instant::now() >= d) {
                    app.depth_hud_until = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn navigate_to(&mut self, target: NodeId, cx: &mut Context<Self>) {
        if target == self.current_root {
            return;
        }
        self.history_back.push(self.current_root);
        self.history_forward.clear();
        self.current_root = target;
        self.hovered_node = None;
        self.selected_node = None;
        self.context_menu = None;
        self.top_files_cache = None;
        self.insights_cache = None;
        cx.notify();
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else {
            return;
        };
        let parent = tree.node(self.current_root).parent;
        if !parent.is_none() {
            self.navigate_to(parent, cx);
        }
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.history_back.pop() {
            self.history_forward.push(self.current_root);
            self.current_root = prev;
            self.hovered_node = None;
            self.selected_node = None;
            self.context_menu = None;
            self.top_files_cache = None;
            cx.notify();
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.history_forward.pop() {
            self.history_back.push(self.current_root);
            self.current_root = next;
            self.hovered_node = None;
            self.selected_node = None;
            self.context_menu = None;
            self.top_files_cache = None;
            cx.notify();
        }
    }

    fn set_filter(&mut self, text: String, _switch_to_top_if_active: bool, cx: &mut Context<Self>) {
        self.filter_text = text;
        self.filter_query = FilterQuery::parse(&self.filter_text);
        self.top_files_cache = None;
        cx.notify();
    }

    fn effective_large_files_raw_query(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(ext) = &self.lf_ext_filter {
            if !ext.is_empty() {
                parts.push(format!("ext:{ext}"));
            }
        }
        if let Some(age) = self.lf_age_filter {
            if !age.is_empty() {
                parts.push(age.to_string());
            }
        }
        if !self.filter_text.trim().is_empty() {
            parts.push(self.filter_text.trim().to_string());
        }
        parts.join(" ")
    }

    fn copy_node_path(&mut self, id: NodeId, cx: &mut Context<Self>) {
        if let Some(tree) = &self.tree {
            let path = tree.full_path(id);
            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
            self.status_message = Some(format!("已复制路径: {path}"));
            cx.notify();
        }
    }

    fn toggle_collector_item(&mut self, id: NodeId, cx: &mut Context<Self>) {
        if let Some(tree) = &self.tree {
            if tree.node(id).flags.contains(NodeFlags::IS_VIRTUAL_SYSTEM) {
                self.status_message = Some("系统占用空间仅供查看，不能加入待清理清单".into());
                cx.notify();
                return;
            }
        }
        if let Some(pos) = self.collector.iter().position(|&x| x == id) {
            self.collector.remove(pos);
        } else {
            self.collector.push(id);
            self.collector_expanded = true;
        }
        cx.notify();
    }

    fn recycle_collector(&mut self, cx: &mut Context<Self>) {
        let Some(tree_arc) = self.tree.clone() else {
            return;
        };
        if self.collector.is_empty() {
            return;
        }
        let ids = self.collector.clone();
        let paths: Vec<String> = ids.iter().map(|&id| tree_arc.full_path(id)).collect();

        match move_to_trash(&paths) {
            Ok(()) => {
                // Temporarily remove from cache so Arc::get_mut succeeds when updating in-place
                let removed_key = self.active_cache_key.clone();
                if let Some(k) = &removed_key {
                    self.scan_cache.remove(k);
                }
                if let Some(tree_mut) = self.tree.as_mut().and_then(Arc::get_mut) {
                    tree_mut.remove_nodes_inplace(&ids);
                }
                if let (Some(k), Some(tr)) = (removed_key, self.tree.clone()) {
                    self.scan_cache.insert(k, tr);
                }
                let count = ids.len();
                self.collector.clear();
                self.collector_expanded = false;
                self.selected_node = None;
                self.hovered_node = None;
                self.top_files_cache = None;
                self.status_message = Some(format!("已将 {count} 项安全移入{}", trash_name()));
            }
            Err(err) => {
                self.status_message = Some(err);
            }
        }
        cx.notify();
    }

    fn ensure_top_files_cache(&mut self) {
        let Some(tree) = &self.tree else {
            return;
        };
        let combined_raw = self.effective_large_files_raw_query();
        let needs_rebuild = match &self.top_files_cache {
            Some(c) => {
                c.cache_key != self.active_cache_key
                    || c.size_mode != self.size_mode
                    || c.filter_raw != combined_raw
            }
            None => true,
        };
        if needs_rebuild {
            let parsed = FilterQuery::parse(&combined_raw);
            let filter_opt = if parsed.is_empty() {
                None
            } else {
                Some(&parsed)
            };
            let (matched_count, matched_bytes, items) =
                tree.top_files_recursive(NodeId::ROOT, self.size_mode, filter_opt, 100);
            self.top_files_cache = Some(TopFilesCache {
                cache_key: self.active_cache_key.clone(),
                size_mode: self.size_mode,
                filter_raw: combined_raw,
                matched_count,
                matched_bytes,
                items,
            });
        }
    }

    fn ensure_insights_cache(&mut self) {
        let Some(tree) = &self.tree else {
            return;
        };
        let needs = match &self.insights_cache {
            Some(c) => c.cache_key != self.active_cache_key || c.size_mode != self.size_mode,
            None => true,
        };
        if needs {
            let extensions = compute_extension_stats(tree, NodeId::ROOT, self.size_mode, 25);
            let ages = compute_age_stats(tree, NodeId::ROOT, self.size_mode);
            self.insights_cache = Some(InsightsCache {
                cache_key: self.active_cache_key.clone(),
                size_mode: self.size_mode,
                extensions,
                ages,
            });
        }
    }

    fn ensure_worktree_cache(&mut self) {
        let Some(tree) = &self.tree else {
            return;
        };
        let needs = match &self.worktree_cache {
            Some(c) => c.cache_key != self.active_cache_key || c.size_mode != self.size_mode,
            None => true,
        };
        if needs {
            let report = analyze_git_worktrees(tree, self.size_mode);
            self.worktree_cache = Some(WorktreeCache {
                cache_key: self.active_cache_key.clone(),
                size_mode: self.size_mode,
                report,
            });
        }
    }

    fn start_duplicate_scan(&mut self, cx: &mut Context<Self>) {
        self.ensure_worktree_cache();
        let Some(tree) = self.tree.clone() else {
            return;
        };
        if let Some(prev_cancel) = &self.dup_cancel {
            prev_cancel.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.dup_cancel = Some(cancel.clone());
        self.dup_scanning = true;
        self.dup_selected_nodes.clear();
        let min_bytes = self.dup_min_mb * 1024 * 1024;
        let quick_mode = self.dup_quick_mode;
        let excluded_wt_roots: Vec<NodeId> = if self.dup_exclude_worktrees {
            self.worktree_cache
                .as_ref()
                .map(|c| {
                    c.report
                        .repos
                        .iter()
                        .flat_map(|r| r.worktrees.iter().map(|w| w.node_id))
                        .filter(|id| !id.is_none())
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        cx.notify();

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rep = find_large_duplicates(
                &tree,
                min_bytes,
                quick_mode,
                &excluded_wt_roots,
                Some(&cancel),
            );
            let _ = tx.send(rep);
        });

        cx.spawn(async move |this, cx| {
            let rep = loop {
                match rx.try_recv() {
                    Ok(r) => break r,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(25))
                            .await;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                }
            };
            let _ = this.update(cx, |app, cx| {
                app.dup_scanning = false;
                app.dup_report = Some(rep);
                cx.notify();
            });
        })
        .detach();
    }

    fn breadcrumbs(&self) -> Vec<(NodeId, String)> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let mut chain = Vec::new();
        let mut cur = self.current_root;
        while !cur.is_none() {
            chain.push((cur, tree.node_name(cur).to_string()));
            if cur == NodeId::ROOT {
                break;
            }
            cur = tree.node(cur).parent;
        }
        chain.reverse();
        chain
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        if self.filter_editing {
            match key {
                "escape" => {
                    self.filter_editing = false;
                    self.set_filter(String::new(), false, cx);
                    return;
                }
                "enter" => {
                    self.filter_editing = false;
                    cx.notify();
                    return;
                }
                "backspace" => {
                    let mut next = self.filter_text.clone();
                    next.pop();
                    self.set_filter(next, false, cx);
                    return;
                }
                _ => {
                    if let Some(ch) = &ev.keystroke.key_char {
                        if !ch.chars().any(|c| c.is_control()) {
                            let mut next = self.filter_text.clone();
                            next.push_str(ch);
                            self.set_filter(next, false, cx);
                            return;
                        }
                    }
                }
            }
        } else if self.view_mode == ViewMode::Analyzer {
            match key {
                "escape" => {
                    if self.context_menu.is_some() {
                        self.context_menu = None;
                        cx.notify();
                    } else if self.selected_node.is_some() {
                        self.selected_node = None;
                        cx.notify();
                    }
                }
                "backspace" => self.go_back(cx),
                "left" if ev.keystroke.modifiers.alt => self.go_back(cx),
                "right" if ev.keystroke.modifiers.alt => self.go_forward(cx),
                "up" if ev.keystroke.modifiers.alt => self.go_up(cx),
                "f" if ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform => {
                    self.filter_editing = true;
                    cx.notify();
                }
                "c" if ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform => {
                    if let Some(id) = self.selected_node {
                        self.copy_node_path(id, cx);
                    }
                }
                "o" if ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform => {
                    if let (Some(id), Some(tree)) = (self.selected_node, &self.tree) {
                        reveal_in_file_manager(&tree.full_path(id));
                    }
                }
                "space" => {
                    if let Some(id) = self.selected_node {
                        self.toggle_collector_item(id, cx);
                    }
                }
                _ => {}
            }
        }
    }

    fn render_dashboard(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let elevated = self.elevated;
        let mac = is_macos();
        let volumes = self.volumes.clone();
        let selected_list: Vec<String> = volumes
            .iter()
            .filter(|v| self.selected_volumes.contains(&v.root_path))
            .map(|v| v.root_path.clone())
            .collect();
        let selected_has_fast = volumes
            .iter()
            .any(|v| self.selected_volumes.contains(&v.root_path) && v.supports_fast_scan);
        let all_selected = !volumes.is_empty() && selected_list.len() == volumes.len();
        let multi_key = Self::normalize_key(&selected_list);
        let multi_cached = !selected_list.is_empty() && self.scan_cache.contains_key(&multi_key);
        let multi_label: String = volumes
            .iter()
            .filter(|v| self.selected_volumes.contains(&v.root_path))
            .map(|v| {
                if mac {
                    v.label.clone()
                } else {
                    v.id.clone()
                }
            })
            .collect::<Vec<_>>()
            .join("、");

        let extra_cached: Vec<(String, u64, usize)> = self
            .scan_cache
            .iter()
            .filter(|(k, _)| {
                !volumes
                    .iter()
                    .any(|v| Self::normalize_key(&[v.root_path.clone()]) == **k)
            })
            .map(|(k, tr)| (k.clone(), tr.scan_duration_ms, tr.nodes.len()))
            .collect();

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.bg_app)
            .text_color(t.text_primary)
            .child(
                div()
                    .h(px(44.0))
                    .px_5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(t.border)
                    .bg(t.bg_panel)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .child("我的磁盘"),
                            )
                            .when(!self.scan_cache.is_empty(), |row| {
                                row.child(
                                    div()
                                        .px_2()
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(t.accent_soft)
                                        .text_xs()
                                        .text_color(t.accent)
                                        .child(format!("已有 {} 份记录", self.scan_cache.len())),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(mac && !elevated, |row| {
                                row.child(
                                    div()
                                        .id("btn-mac-fda")
                                        .px_2p5()
                                        .py_1()
                                        .rounded(px(6.0))
                                        .bg(t.accent_soft)
                                        .border_1()
                                        .border_color(t.accent)
                                        .text_xs()
                                        .text_color(t.accent)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            request_elevated_access(None);
                                            this.status_message = Some(
                                                "已在系统设置中打开「完全磁盘访问权限」，开启后可扫描全部系统目录。".into(),
                                            );
                                            cx.notify();
                                        }))
                                        .child("开启完全磁盘访问"),
                                )
                            })
                            .child(
                                div()
                                    .id("btn-refresh-vol")
                                    .px_3()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .bg(t.bg_card)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_card_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.volumes = list_volumes();
                                        cx.notify();
                                    }))
                                    .child("刷新"),
                            )
                            .child(
                                div()
                                    .id("btn-theme-dash")
                                    .px_3()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .bg(t.bg_card)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_card_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.theme = if this.theme.dark {
                                            Theme::light()
                                        } else {
                                            Theme::dark()
                                        };
                                        cx.notify();
                                    }))
                                    .child(if t.dark { "浅色" } else { "深色" }),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .px_8()
                    .py_6()
                    .child(
                        div()
                            .w(px(700.0))
                            .flex()
                            .flex_col()
                            .gap_3p5()
                            .child(
                                div()
                                    .flex()
                                    .items_end()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xl()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .child("选择要分析的磁盘"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.text_secondary)
                                                    .child("勾选多个磁盘可一起查看，扫过的结果随时秒开。"),
                                            ),
                                    )
                                    .when(!selected_list.is_empty(), |row| {
                                        let targets_fast = selected_list.clone();
                                        let targets_walk = selected_list.clone();
                                        let join_arg = selected_list
                                            .iter()
                                            .map(|s| s.trim().trim_end_matches('\\'))
                                            .collect::<Vec<_>>()
                                            .join(",");
                                        let m_key = multi_key.clone();
                                        let fast_label = if multi_cached {
                                            "↻ 重扫".to_string()
                                        } else if all_selected && volumes.len() > 1 {
                                            "极速扫描全部".to_string()
                                        } else {
                                            format!("极速扫描 {multi_label}")
                                        };
                                        let view_label = if all_selected && volumes.len() > 1 {
                                            "查看全部".to_string()
                                        } else {
                                            format!("查看 {multi_label}")
                                        };

                                        row.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .when(multi_cached, |r| {
                                                    let mk = m_key.clone();
                                                    r.child(
                                                        div()
                                                            .id("btn-multi-open")
                                                            .px_3()
                                                            .py_1p5()
                                                            .rounded(px(7.0))
                                                            .bg(t.accent)
                                                            .text_xs()
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(gpui::rgb(0xFFFFFF))
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                this.open_cached_tree(&mk, cx);
                                                            }))
                                                            .child(view_label),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .id("btn-multi-scan")
                                                        .px_3()
                                                        .py_1p5()
                                                        .rounded(px(7.0))
                                                        .bg(if multi_cached { t.bg_card } else { t.accent })
                                                        .border_1()
                                                        .border_color(if multi_cached { t.border_strong } else { t.accent })
                                                        .text_xs()
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(if multi_cached { t.text_primary } else { gpui::rgb(0xFFFFFF) })
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if !mac && selected_has_fast && !elevated {
                                                                if request_elevated_access(Some(&join_arg)) {
                                                                    cx.quit();
                                                                    return;
                                                                }
                                                                this.status_message = Some("已取消授权，可改用普通扫描。".into());
                                                                cx.notify();
                                                                return;
                                                            }
                                                            let pref = if selected_has_fast && (mac || elevated) {
                                                                ScanPreference::ForceFast
                                                            } else {
                                                                ScanPreference::Auto
                                                            };
                                                            this.start_scan_targets(
                                                                targets_fast.clone(),
                                                                pref,
                                                                true,
                                                                cx,
                                                            );
                                                        }))
                                                        .child(fast_label),
                                                )
                                                .when(!mac && !multi_cached && selected_has_fast && !elevated, |r| {
                                                    r.child(
                                                        div()
                                                            .id("btn-multi-walk")
                                                            .px_3()
                                                            .py_1p5()
                                                            .rounded(px(7.0))
                                                            .bg(t.bg_card)
                                                            .border_1()
                                                            .border_color(t.border_strong)
                                                            .text_xs()
                                                            .text_color(t.text_primary)
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(t.bg_card_hover))
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                this.start_scan_targets(
                                                                    targets_walk.clone(),
                                                                    ScanPreference::ForceWalk,
                                                                    true,
                                                                    cx,
                                                                );
                                                            }))
                                                            .child("普通扫描"),
                                                    )
                                                }),
                                        )
                                    }),
                            )
                            .children(volumes.into_iter().enumerate().map(|(idx, vol)| {
                                let ratio = if vol.metrics.total_bytes > 0 {
                                    (vol.metrics.used_bytes as f32 / vol.metrics.total_bytes as f32)
                                        .clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                let bar_color = if ratio > 0.90 {
                                    t.danger
                                } else if ratio > 0.75 {
                                    gpui::rgb(0xE09F3E)
                                } else {
                                    t.accent
                                };
                                let vol_key = Self::normalize_key(&[vol.root_path.clone()]);
                                let cached_info = self
                                    .scan_cache
                                    .get(&vol_key)
                                    .map(|tr| (tr.scan_duration_ms, tr.nodes.len()));
                                let is_checked = self.selected_volumes.contains(&vol.root_path);
                                let root_for_chk = vol.root_path.clone();
                                let root_for_fast = vol.root_path.clone();
                                let root_for_walk = vol.root_path.clone();
                                let supports_fast = vol.supports_fast_scan;
                                let vol_badge = vol.id.clone();
                                let label_display = if vol.label.is_empty() {
                                    "本地磁盘".to_string()
                                } else {
                                    vol.label.clone()
                                };

                                div()
                                    .p_4()
                                    .rounded(px(12.0))
                                    .bg(t.bg_card)
                                    .border_1()
                                    .border_color(if is_checked { t.border_strong } else { t.border })
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_3()
                                                    // Multi-select checkbox
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!("chk-{idx}")))
                                                            .w(px(18.0))
                                                            .h(px(18.0))
                                                            .rounded(px(5.0))
                                                            .bg(if is_checked { t.accent } else { t.bg_input })
                                                            .border_1()
                                                            .border_color(if is_checked { t.accent } else { t.border_strong })
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .text_xs()
                                                            .text_color(gpui::rgb(0xFFFFFF))
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                if this.selected_volumes.contains(&root_for_chk) {
                                                                    this.selected_volumes.remove(&root_for_chk);
                                                                } else {
                                                                    this.selected_volumes.insert(root_for_chk.clone());
                                                                }
                                                                cx.notify();
                                                            }))
                                                            .child(if is_checked { "✓" } else { "" }),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(36.0))
                                                            .h(px(36.0))
                                                            .rounded(px(9.0))
                                                            .bg(t.accent_soft)
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .text_base()
                                                            .font_weight(gpui::FontWeight::BOLD)
                                                            .text_color(t.accent)
                                                            .child(vol_badge),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_col()
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_2()
                                                                    .child(
                                                                        div()
                                                                            .text_sm()
                                                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                                                            .child(label_display),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .px_1p5()
                                                                            .py(px(1.0))
                                                                            .rounded(px(4.0))
                                                                            .bg(t.bg_input)
                                                                            .text_xs()
                                                                            .text_color(t.text_muted)
                                                                            .child(vol.filesystem.clone()),
                                                                    )
                                                                    .when_some(cached_info, |r, (ms, _cnt)| {
                                                                        r.child(
                                                                            div()
                                                                                .px_1p5()
                                                                                .py(px(1.0))
                                                                                .rounded(px(4.0))
                                                                                .bg(gpui::rgba(0x2DD4BF22))
                                                                                .text_xs()
                                                                                .text_color(gpui::rgb(0x2DD4BF))
                                                                                .child(format!("已扫描 · {:.1}s", ms as f64 / 1000.0)),
                                                                        )
                                                                    }),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(t.text_secondary)
                                                                    .child(format!(
                                                                        "已用 {} / {}  ·  剩余 {} ({:.1}%)",
                                                                        format_bytes(vol.metrics.used_bytes),
                                                                        format_bytes(vol.metrics.total_bytes),
                                                                        format_bytes(vol.metrics.free_bytes),
                                                                        ratio * 100.0
                                                                    )),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .when(cached_info.is_some(), |row| {
                                                        let open_k = vol_key.clone();
                                                        row.child(
                                                            div()
                                                                .id(SharedString::from(format!("open-{idx}")))
                                                                .px_3()
                                                                .py_1p5()
                                                                .rounded(px(7.0))
                                                                .bg(t.accent)
                                                                .text_xs()
                                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                                .text_color(gpui::rgb(0xFFFFFF))
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    this.open_cached_tree(&open_k, cx);
                                                                }))
                                                                .child("查看"),
                                                        )
                                                    })
                                                    .when(!mac && supports_fast && !elevated && cached_info.is_none(), |row| {
                                                        let target = root_for_fast.clone();
                                                        row.child(
                                                            div()
                                                                .id(SharedString::from(format!("elev-{idx}")))
                                                                .px_3()
                                                                .py_1p5()
                                                                .rounded(px(7.0))
                                                                .bg(t.accent)
                                                                .text_xs()
                                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                                .text_color(gpui::rgb(0xFFFFFF))
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    if request_elevated_access(Some(&target)) {
                                                                        cx.quit();
                                                                    } else {
                                                                        this.status_message = Some("已取消授权，可改用普通扫描。".into());
                                                                        cx.notify();
                                                                    }
                                                                }))
                                                                .child("极速扫描"),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!("scan-{idx}")))
                                                            .px_3()
                                                            .py_1p5()
                                                            .rounded(px(7.0))
                                                            .bg(if cached_info.is_none() && supports_fast && (mac || elevated) {
                                                                t.accent
                                                            } else {
                                                                t.bg_input
                                                            })
                                                            .border_1()
                                                            .border_color(if cached_info.is_none() && supports_fast && (mac || elevated) {
                                                                t.accent
                                                            } else {
                                                                t.border_strong
                                                            })
                                                            .text_xs()
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(if cached_info.is_none() && supports_fast && (mac || elevated) {
                                                                gpui::rgb(0xFFFFFF)
                                                            } else {
                                                                t.text_primary
                                                            })
                                                            .cursor_pointer()
                                                            .hover(|s| s.opacity(0.9))
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                let pref = if supports_fast && (mac || elevated) {
                                                                    ScanPreference::ForceFast
                                                                } else {
                                                                    ScanPreference::ForceWalk
                                                                };
                                                                this.start_scan(root_for_walk.clone(), pref, cx);
                                                            }))
                                                            .child(if cached_info.is_some() {
                                                                "↻ 重扫"
                                                            } else if supports_fast && (mac || elevated) {
                                                                "极速扫描"
                                                            } else {
                                                                "普通扫描"
                                                            }),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h(px(6.0))
                                            .w_full()
                                            .rounded(px(3.0))
                                            .bg(t.bg_input)
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(gpui::relative(ratio))
                                                    .rounded(px(3.0))
                                                    .bg(bar_color),
                                            ),
                                    )
                            }))
                            .when(!extra_cached.is_empty(), |col| {
                                col.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(t.text_muted)
                                                .child("最近扫描："),
                                        )
                                        .children(extra_cached.into_iter().enumerate().map(
                                            |(ei, (k, ms, _cnt))| {
                                                let open_k = k.clone();
                                                div()
                                                    .id(SharedString::from(format!("ecache-{ei}")))
                                                    .px_2p5()
                                                    .py_1()
                                                    .rounded(px(7.0))
                                                    .bg(t.bg_card)
                                                    .border_1()
                                                    .border_color(t.border_strong)
                                                    .text_xs()
                                                    .text_color(t.accent)
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(t.accent_soft))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.open_cached_tree(&open_k, cx);
                                                    }))
                                                    .child(format!("{k} ({:.1}s)", ms as f64 / 1000.0))
                                            },
                                        )),
                                )
                            })
                            .child(
                                div()
                                    .id("btn-pick-folder")
                                    .mt_1()
                                    .py_3()
                                    .rounded(px(10.0))
                                    .border_1()
                                    .border_dashed()
                                    .border_color(t.border_strong)
                                    .bg(t.bg_panel)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_sm()
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                            this.start_scan(
                                                folder.to_string_lossy().into_owned(),
                                                ScanPreference::ForceWalk,
                                                cx,
                                            );
                                        }
                                    }))
                                    .child("+ 扫描指定文件夹..."),
                            )
                            .when_some(self.status_message.clone(), |el, msg| {
                                el.child(
                                    div()
                                        .px_3()
                                        .py_2()
                                        .rounded(px(8.0))
                                        .bg(t.danger_soft)
                                        .text_xs()
                                        .text_color(t.danger)
                                        .child(msg),
                                )
                            }),
                    ),
            )
    }

    fn render_scanning(
        &self,
        target: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let elapsed_secs = self
            .scan_started_at
            .map(|s| s.elapsed().as_secs_f32())
            .unwrap_or(0.0);

        window.request_animation_frame();

        let snap = self.scan_progress.as_ref().map(|p| p.snapshot());
        let phase = snap.map(|s| s.phase).unwrap_or(ScanPhase::Preparing);
        let items = snap.map(|s| s.items_found).unwrap_or(0);
        let bytes_done = snap.map(|s| s.bytes_done).unwrap_or(0);
        let is_mft = snap.map(|s| s.is_mft).unwrap_or(false);
        let pct_opt = snap.and_then(|s| s.percent);

        let bar_ratio = match pct_opt {
            Some(p) => p.clamp(0.02, 1.0),
            None => 0.25 + 0.55 * (0.5 + 0.5 * (elapsed_secs * 1.4).sin()),
        };

        let stage_desc = match phase {
            ScanPhase::Preparing => "正在准备读取磁盘信息...",
            ScanPhase::Reading => {
                if is_mft {
                    "正在高速读取磁盘文件目录..."
                } else {
                    "正在扫描文件夹与文件大小..."
                }
            }
            ScanPhase::BuildingTree => "正在整理文件夹层级结构...",
            ScanPhase::Finalizing => "正在汇总空间占用并排序...",
            ScanPhase::Done => "分析完成，正在打开空间地图...",
        };

        let throughput_str = if elapsed_secs > 0.15 && bytes_done > 0 {
            let bps = (bytes_done as f64 / elapsed_secs as f64) as u64;
            format!("{}/s", format_bytes(bps))
        } else {
            "准备中".to_string()
        };

        let pct_label = match pct_opt {
            Some(p) => format!("{:.1}%", p * 100.0),
            None => format_bytes(bytes_done),
        };

        let phase_idx: u8 = match phase {
            ScanPhase::Preparing | ScanPhase::Reading => 0,
            ScanPhase::BuildingTree => 1,
            ScanPhase::Finalizing | ScanPhase::Done => 2,
        };
        let phase_labels = ["读取目录", "整理结构", "汇总空间"];

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.bg_app)
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(480.0))
                    .px_7()
                    .py_6()
                    .rounded(px(18.0))
                    .bg(t.bg_card)
                    .border_1()
                    .border_color(t.border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .w(px(230.0))
                            .h(px(230.0))
                            .rounded(px(16.0))
                            .bg(t.treemap_canvas_bg)
                            .border_1()
                            .border_color(t.border)
                            .overflow_hidden()
                            .child(render_radar_canvas(elapsed_secs, t)),
                    )
                    .child(
                        div()
                            .mt_5()
                            .text_base()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(format!("正在分析 {target}")),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_xs()
                            .text_color(t.text_secondary)
                            .child(stage_desc),
                    )
                    .child(
                        div()
                            .mt_4()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(phase_labels.into_iter().enumerate().map(|(pi, label)| {
                                let pi_u8 = pi as u8;
                                let is_active = pi_u8 == phase_idx;
                                let is_done = pi_u8 < phase_idx;
                                div()
                                    .px_2p5()
                                    .py_1()
                                    .rounded(px(999.0))
                                    .bg(if is_active { t.accent_soft } else { t.bg_input })
                                    .border_1()
                                    .border_color(if is_active { t.accent } else { t.bg_input })
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .text_color(if is_active {
                                        t.text_primary
                                    } else if is_done {
                                        t.text_secondary
                                    } else {
                                        t.text_muted
                                    })
                                    .child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded(px(3.0))
                                            .bg(if is_active {
                                                t.accent
                                            } else if is_done {
                                                gpui::rgb(0x4ED4B5)
                                            } else {
                                                t.text_muted
                                            }),
                                    )
                                    .child(label)
                            })),
                    )
                    .child(
                        div()
                            .mt_4()
                            .w_full()
                            .h(px(6.0))
                            .rounded(px(3.0))
                            .bg(t.bg_input)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(bar_ratio))
                                    .rounded(px(3.0))
                                    .bg(gpui::rgb(0x4FA8FF)),
                            ),
                    )
                    .child(
                        div()
                            .mt_2p5()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(t.text_secondary)
                            .child(format!("已扫描 {} 项", format_with_commas(items)))
                            .child(format!(
                                "{throughput_str}  ·  {pct_label}  ·  {:.1}s",
                                elapsed_secs
                            )),
                    )
                    .child(
                        div()
                            .id("btn-cancel-scan")
                            .mt_4()
                            .px_4()
                            .py_1p5()
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(t.border_strong)
                            .bg(t.bg_panel)
                            .text_xs()
                            .text_color(t.text_secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(p) = &this.scan_progress {
                                    p.cancel();
                                }
                                cx.notify();
                            }))
                            .child("取消扫描"),
                    ),
            )
    }

    fn render_analyzer(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        if self.analyzer_page == AnalyzerPage::LargeFiles {
            self.ensure_top_files_cache();
            self.ensure_insights_cache();
        }
        self.ensure_worktree_cache();

        let Some(tree) = self.tree.clone() else {
            return div().size_full().bg(t.bg_app);
        };
        let wt_total_count = self
            .worktree_cache
            .as_ref()
            .map(|c| c.report.total_worktree_count)
            .unwrap_or(0);
        let dup_group_count = self.dup_report.as_ref().map(|r| r.groups.len());

        let cur_node = tree.node(self.current_root);
        let cur_total = cur_node.size(self.size_mode).max(1);
        let breadcrumbs = self.breadcrumbs();
        let can_back = !self.history_back.is_empty();
        let can_fwd = !self.history_forward.is_empty();
        let can_up = !cur_node.parent.is_none();

        let filter = self.filter_query.clone();
        let direct_ranked: Vec<NodeId> = tree
            .children(self.current_root)
            .iter()
            .copied()
            .filter(|&cid| tree.node(cid).size(self.size_mode) > 0)
            .take(60)
            .collect();

        let (top_matched_count, top_matched_bytes, top_files_list) = match &self.top_files_cache {
            Some(c) => (c.matched_count, c.matched_bytes, c.items.clone()),
            None => (0, 0, Vec::new()),
        };

        let breakdown = tree.category_breakdown(self.current_root, self.size_mode);
        let collector_set: HashSet<NodeId> = self.collector.iter().copied().collect();
        let collector_total_bytes: u64 = self
            .collector
            .iter()
            .map(|&id| tree.node(id).size(self.size_mode))
            .sum();

        let treemap_el = render_treemap_canvas(
            tree.clone(),
            self.current_root,
            self.size_mode,
            self.color_mode,
            self.treemap_depth,
            filter,
            self.hovered_node,
            self.selected_node,
            collector_set.clone(),
            t,
            self.layout_cache.clone(),
            |hit, this: &mut Self, _w, cx| {
                if this.hovered_node != hit {
                    this.hovered_node = hit;
                    cx.notify();
                }
            },
            |item, _click_count, btn, pos, this: &mut Self, _w, cx| {
                let hit = item.node_id;
                match btn {
                    MouseButton::Left => {
                        this.filter_editing = false;
                        this.context_menu = None;
                        if item.aggregate_count > 0 {
                            // Single click on aggregated tiny-files tile enters its parent directory
                            this.navigate_to(hit, cx);
                            return;
                        }
                        if let Some(tr) = &this.tree {
                            if tr.node(hit).is_dir() && hit != this.current_root {
                                // Single click on any directory enters immediately
                                this.navigate_to(hit, cx);
                                return;
                            }
                        }
                        this.selected_node = Some(hit);
                        cx.notify();
                    }
                    MouseButton::Right => {
                        this.filter_editing = false;
                        this.selected_node = Some(hit);
                        this.context_menu = Some(ContextMenuState {
                            node_id: hit,
                            position: pos,
                        });
                        cx.notify();
                    }
                    _ => {}
                }
            },
            |delta, this: &mut Self, _w, cx| {
                let next = (this.treemap_depth as i8 + delta).clamp(1, 5) as u8;
                if next != this.treemap_depth {
                    this.treemap_depth = next;
                    this.show_depth_hud(cx);
                }
            },
            cx,
        );

        let collector_items_display: Vec<(NodeId, String, String)> = self
            .collector
            .iter()
            .map(|&id| {
                (
                    id,
                    tree.full_path(id),
                    format_bytes(tree.node(id).size(self.size_mode)),
                )
            })
            .collect();

        // Floating hover bar text (only shown while hovering inside Treemap)
        let hover_bar_info = self.hovered_node.map(|hid| {
            let hn = tree.node(hid);
            let sz = hn.size(self.size_mode);
            let pct = (sz as f64 / cur_total as f64) * 100.0;
            (
                tree.full_path(hid),
                format!("{} ({:.1}%)", format_bytes(sz), pct),
            )
        });

        let insights_exts = self
            .insights_cache
            .as_ref()
            .map(|c| c.extensions.clone())
            .unwrap_or_default();
        let insights_ages = self
            .insights_cache
            .as_ref()
            .map(|c| c.ages.clone())
            .unwrap_or_default();
        let wt_report_snapshot = self.worktree_cache.as_ref().map(|c| c.report.clone());
        let dup_report_snapshot = self.dup_report.clone();
        let active_page = self.analyzer_page;
        let root_total_bytes = tree.node(NodeId::ROOT).size(self.size_mode);

        let context_menu_state = self.context_menu;

        div()
            .flex()
            .flex_col()
            .size_full()
            .relative()
            .bg(t.bg_app)
            .text_color(t.text_primary)
            // Mouse side buttons for Back / Forward navigation
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| this.go_back(cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, _, cx| this.go_forward(cx)),
            )
            // 1. Global Fixed Top Toolbar (identical across ALL 4 tabs — never jumps!)
            .child(
                div()
                    .h(px(44.0))
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .border_b_1()
                    .border_color(t.border)
                    .bg(t.bg_panel)
                    // Left: [磁盘] + Fixed 4-Tab Switcher
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .id("btn-home")
                                    .px_2p5()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .bg(t.bg_card)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_xs()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_card_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.context_menu = None;
                                        this.view_mode = ViewMode::Dashboard;
                                        this.volumes = list_volumes();
                                        cx.notify();
                                    }))
                                    .child("磁盘"),
                            )
                            .child(
                                div()
                                    .p(px(2.0))
                                    .rounded(px(8.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(t.border)
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .id("page-tab-treemap")
                                            .px_2p5()
                                            .py_1()
                                            .rounded(px(6.0))
                                            .bg(if active_page == AnalyzerPage::Treemap {
                                                t.bg_card
                                            } else {
                                                t.bg_input
                                            })
                                            .text_xs()
                                            .font_weight(if active_page == AnalyzerPage::Treemap {
                                                gpui::FontWeight::SEMIBOLD
                                            } else {
                                                gpui::FontWeight::NORMAL
                                            })
                                            .text_color(if active_page == AnalyzerPage::Treemap {
                                                t.text_primary
                                            } else {
                                                t.text_secondary
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.analyzer_page = AnalyzerPage::Treemap;
                                                this.filter_editing = false;
                                                cx.notify();
                                            }))
                                            .child("空间地图"),
                                    )
                                    .child(
                                        div()
                                            .id("page-tab-largefiles")
                                            .px_2p5()
                                            .py_1()
                                            .rounded(px(6.0))
                                            .bg(if active_page == AnalyzerPage::LargeFiles {
                                                t.bg_card
                                            } else {
                                                t.bg_input
                                            })
                                            .text_xs()
                                            .font_weight(if active_page == AnalyzerPage::LargeFiles {
                                                gpui::FontWeight::SEMIBOLD
                                            } else {
                                                gpui::FontWeight::NORMAL
                                            })
                                            .text_color(if active_page == AnalyzerPage::LargeFiles {
                                                t.text_primary
                                            } else {
                                                t.text_secondary
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.analyzer_page = AnalyzerPage::LargeFiles;
                                                this.ensure_top_files_cache();
                                                this.ensure_insights_cache();
                                                cx.notify();
                                            }))
                                            .child("大文件"),
                                    )
                                    .child(
                                        div()
                                            .id("page-tab-dups")
                                            .px_2p5()
                                            .py_1()
                                            .rounded(px(6.0))
                                            .bg(if active_page == AnalyzerPage::Duplicates {
                                                t.bg_card
                                            } else {
                                                t.bg_input
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_xs()
                                            .font_weight(if active_page == AnalyzerPage::Duplicates {
                                                gpui::FontWeight::SEMIBOLD
                                            } else {
                                                gpui::FontWeight::NORMAL
                                            })
                                            .text_color(if active_page == AnalyzerPage::Duplicates {
                                                t.text_primary
                                            } else {
                                                t.text_secondary
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.analyzer_page = AnalyzerPage::Duplicates;
                                                this.filter_editing = false;
                                                cx.notify();
                                            }))
                                            .child("重复大文件")
                                            .when_some(dup_group_count, |r, cnt| {
                                                r.child(
                                                    div()
                                                        .px_1p5()
                                                        .rounded(px(999.0))
                                                        .bg(gpui::rgba(0x818CF826))
                                                        .text_xs()
                                                        .text_color(gpui::rgb(0xA5B4FC))
                                                        .child(format!("{cnt}")),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("page-tab-worktrees")
                                            .px_2p5()
                                            .py_1()
                                            .rounded(px(6.0))
                                            .bg(if active_page == AnalyzerPage::Worktrees {
                                                t.bg_card
                                            } else {
                                                t.bg_input
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_xs()
                                            .font_weight(if active_page == AnalyzerPage::Worktrees {
                                                gpui::FontWeight::SEMIBOLD
                                            } else {
                                                gpui::FontWeight::NORMAL
                                            })
                                            .text_color(if active_page == AnalyzerPage::Worktrees {
                                                t.text_primary
                                            } else {
                                                t.text_secondary
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.analyzer_page = AnalyzerPage::Worktrees;
                                                this.filter_editing = false;
                                                this.ensure_worktree_cache();
                                                cx.notify();
                                            }))
                                            .child("Git Worktree")
                                            .when(wt_total_count > 0, |r| {
                                                r.child(
                                                    div()
                                                        .px_1p5()
                                                        .rounded(px(999.0))
                                                        .bg(gpui::rgba(0x2DD4BF22))
                                                        .text_xs()
                                                        .text_color(gpui::rgb(0x2DD4BF))
                                                        .child(format!("{wt_total_count}")),
                                                )
                                            }),
                                    ),
                            ),
                    )
                    // Right: Scope badge + global size mode & theme toggles
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(format!(
                                        "{}（{}）",
                                        tree.root_path,
                                        format_bytes(root_total_bytes)
                                    )),
                            )
                            .child(
                                div()
                                    .id("btn-sizemode")
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .bg(t.bg_card)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_card_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.size_mode = match this.size_mode {
                                            SizeMode::Allocated => SizeMode::Logical,
                                            SizeMode::Logical => SizeMode::Allocated,
                                        };
                                        this.top_files_cache = None;
                                        this.insights_cache = None;
                                        this.worktree_cache = None;
                                        cx.notify();
                                    }))
                                    .child(match self.size_mode {
                                        SizeMode::Allocated => "实际占用",
                                        SizeMode::Logical => "文件大小",
                                    }),
                            )
                            .child(
                                div()
                                    .id("btn-theme")
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.0))
                                    .bg(t.bg_card)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_card_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.theme = if this.theme.dark {
                                            Theme::light()
                                        } else {
                                            Theme::dark()
                                        };
                                        cx.notify();
                                    }))
                                    .child(if t.dark { "浅" } else { "深" }),
                            ),
                    ),
            )
            // 2. Main Body: switches cleanly between Treemap | LargeFiles | Duplicates | Worktrees
            .when(active_page == AnalyzerPage::LargeFiles, |root| {
                let lf_el = render_large_files_page(
                    &tree,
                    self.size_mode,
                    &insights_exts,
                    &insights_ages,
                    top_matched_count,
                    top_matched_bytes,
                    &top_files_list,
                    &self.filter_text,
                    self.filter_editing,
                    self.lf_ext_filter.as_deref(),
                    self.lf_age_filter,
                    &collector_set,
                    t,
                    |action, this: &mut Self, window, cx| match action {
                        LargeFilesAction::FocusSearch => {
                            this.context_menu = None;
                            this.filter_editing = true;
                            this.focus_handle.focus(window, cx);
                            cx.notify();
                        }
                        LargeFilesAction::SetQuickPreset(q) => {
                            this.filter_editing = false;
                            this.set_filter(q, false, cx);
                        }
                        LargeFilesAction::ToggleExt(ext) => {
                            this.filter_editing = false;
                            if ext.is_empty() || this.lf_ext_filter.as_deref() == Some(ext.as_str())
                            {
                                this.lf_ext_filter = None;
                            } else {
                                this.lf_ext_filter = Some(ext);
                            }
                            this.top_files_cache = None;
                            cx.notify();
                        }
                        LargeFilesAction::ToggleAge(age_q) => {
                            this.filter_editing = false;
                            if age_q.is_empty() || this.lf_age_filter == Some(age_q) {
                                this.lf_age_filter = None;
                            } else {
                                this.lf_age_filter = Some(age_q);
                            }
                            this.top_files_cache = None;
                            cx.notify();
                        }
                        LargeFilesAction::ClearAllFilters => {
                            this.filter_editing = false;
                            this.lf_ext_filter = None;
                            this.lf_age_filter = None;
                            this.set_filter(String::new(), false, cx);
                        }
                        LargeFilesAction::ToggleCollector(nid) => {
                            this.toggle_collector_item(nid, cx);
                        }
                        LargeFilesAction::LocateInTreemap(nid) => {
                            if let Some(tr) = &this.tree {
                                let parent = tr.node(nid).parent;
                                if !parent.is_none() {
                                    this.navigate_to(parent, cx);
                                }
                                this.selected_node = Some(nid);
                                this.analyzer_page = AnalyzerPage::Treemap;
                                cx.notify();
                            }
                        }
                    },
                    cx,
                );
                root.child(div().flex_1().min_h_0().w_full().child(lf_el))
            })
            .when(active_page == AnalyzerPage::Duplicates, |root| {
                let dup_el = render_duplicates_page(
                    dup_report_snapshot.as_ref(),
                    self.dup_scanning,
                    self.dup_min_mb,
                    self.dup_quick_mode,
                    self.dup_exclude_worktrees,
                    wt_total_count,
                    &self.dup_selected_nodes,
                    t,
                    |action, this: &mut Self, _w, cx| match action {
                        DuplicateAction::SetThresholdMB(mb) => {
                            if this.dup_min_mb != mb {
                                this.dup_min_mb = mb;
                                this.dup_report = None;
                                this.dup_selected_nodes.clear();
                                cx.notify();
                            }
                        }
                        DuplicateAction::ToggleQuickMode => {
                            this.dup_quick_mode = !this.dup_quick_mode;
                            this.dup_report = None;
                            this.dup_selected_nodes.clear();
                            cx.notify();
                        }
                        DuplicateAction::ToggleExcludeWorktrees => {
                            this.dup_exclude_worktrees = !this.dup_exclude_worktrees;
                            this.dup_report = None;
                            this.dup_selected_nodes.clear();
                            cx.notify();
                        }
                        DuplicateAction::OpenWorktreePage => {
                            this.analyzer_page = AnalyzerPage::Worktrees;
                            this.ensure_worktree_cache();
                            cx.notify();
                        }
                        DuplicateAction::StartScan => this.start_duplicate_scan(cx),
                        DuplicateAction::SmartSelectRedundant => {
                            this.dup_selected_nodes.clear();
                            if let Some(rep) = &this.dup_report {
                                for g in &rep.groups {
                                    for c in &g.copies {
                                        if !c.suggested_keep {
                                            this.dup_selected_nodes.insert(c.node_id);
                                        }
                                    }
                                }
                            }
                            cx.notify();
                        }
                        DuplicateAction::ClearSelection => {
                            this.dup_selected_nodes.clear();
                            cx.notify();
                        }
                        DuplicateAction::ToggleSelectNode(nid) => {
                            if !this.dup_selected_nodes.remove(&nid) {
                                this.dup_selected_nodes.insert(nid);
                            }
                            cx.notify();
                        }
                        DuplicateAction::StageSelectedToCollector => {
                            let ids: Vec<NodeId> =
                                this.dup_selected_nodes.iter().copied().collect();
                            let mut added = 0usize;
                            for id in ids {
                                if !this.collector.contains(&id) {
                                    this.collector.push(id);
                                    added += 1;
                                }
                            }
                            if added > 0 {
                                this.collector_expanded = true;
                                this.status_message = Some(format!(
                                    "已将 {added} 个重复文件加入底部待清理清单（可一键移入回收站）"
                                ));
                            }
                            this.dup_selected_nodes.clear();
                            cx.notify();
                        }
                        DuplicateAction::LocateInTreemap(nid) => {
                            if let Some(tr) = &this.tree {
                                let parent = tr.node(nid).parent;
                                if !parent.is_none() {
                                    this.navigate_to(parent, cx);
                                }
                                this.selected_node = Some(nid);
                                this.analyzer_page = AnalyzerPage::Treemap;
                                cx.notify();
                            }
                        }
                    },
                    cx,
                );
                root.child(div().flex_1().min_h_0().w_full().child(dup_el))
            })
            .when(active_page == AnalyzerPage::Worktrees, |root| {
                let rep = wt_report_snapshot.unwrap_or_default();
                let wt_el = render_worktree_page(
                    &rep,
                    self.only_repos_with_worktrees,
                    self.wt_sort_by_worktree,
                    self.wt_active_repo.as_deref(),
                    &self.wt_selected_paths,
                    t,
                    |action, this: &mut Self, _w, cx| match action {
                        WorktreeAction::SelectRepo(main_path) => {
                            this.wt_active_repo = Some(main_path);
                            cx.notify();
                        }
                        WorktreeAction::LocateInTreemap(nid) => {
                            this.analyzer_page = AnalyzerPage::Treemap;
                            this.navigate_to(nid, cx);
                        }
                        WorktreeAction::ToggleSelectPath(path) => {
                            if !this.wt_selected_paths.remove(&path) {
                                this.wt_selected_paths.insert(path);
                            }
                            cx.notify();
                        }
                        WorktreeAction::SelectRepoAll(main_path) => {
                            if let Some(c) = &this.worktree_cache {
                                if let Some(r) =
                                    c.report.repos.iter().find(|r| r.main_path == main_path)
                                {
                                    for w in &r.worktrees {
                                        this.wt_selected_paths.insert(w.path.clone());
                                    }
                                }
                            }
                            cx.notify();
                        }
                        WorktreeAction::SelectRepoStaleDays(main_path, days) => {
                            let now = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(0);
                            let cutoff = days * 86400;
                            if let Some(c) = &this.worktree_cache {
                                if let Some(r) =
                                    c.report.repos.iter().find(|r| r.main_path == main_path)
                                {
                                    for w in &r.worktrees {
                                        if w.cross_disk
                                            || (w.last_modified_ts > 0
                                                && now.saturating_sub(w.last_modified_ts) >= cutoff)
                                        {
                                            this.wt_selected_paths.insert(w.path.clone());
                                        }
                                    }
                                }
                            }
                            cx.notify();
                        }
                        WorktreeAction::ClearRepoSelection(main_path) => {
                            if let Some(c) = &this.worktree_cache {
                                if let Some(r) =
                                    c.report.repos.iter().find(|r| r.main_path == main_path)
                                {
                                    for w in &r.worktrees {
                                        this.wt_selected_paths.remove(&w.path);
                                    }
                                }
                            }
                            cx.notify();
                        }
                        WorktreeAction::ClearAllSelection => {
                            this.wt_selected_paths.clear();
                            cx.notify();
                        }
                        WorktreeAction::ToggleOnlyWithWorktrees => {
                            this.only_repos_with_worktrees = !this.only_repos_with_worktrees;
                            cx.notify();
                        }
                        WorktreeAction::ToggleSortByWorktree => {
                            this.wt_sort_by_worktree = !this.wt_sort_by_worktree;
                            cx.notify();
                        }
                        WorktreeAction::CopySelectedPrompt => {
                            if let Some(c) = &this.worktree_cache {
                                let prompt =
                                    build_clean_worktree_prompt(&c.report, &this.wt_selected_paths);
                                let cnt = this.wt_selected_paths.len();
                                cx.write_to_clipboard(ClipboardItem::new_string(prompt));
                                this.status_message = Some(format!(
                                    "已复制 {cnt} 个 Worktree 的 AI 清理提示词到剪贴板，可直接粘贴给 Agent 处理"
                                ));
                                cx.notify();
                            }
                        }
                    },
                    cx,
                );
                root.child(div().flex_1().min_h_0().w_full().child(wt_el))
            })
            .when(active_page == AnalyzerPage::Treemap, |root| {
                root.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    // Treemap Dedicated Sub-toolbar (only shown on 空间地图 page)
                    .child(
                        div()
                            .h(px(38.0))
                            .flex_shrink_0()
                            .px_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .border_b_1()
                            .border_color(t.border)
                            .bg(t.bg_app)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .id("btn-back")
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .bg(t.bg_card)
                                            .border_1()
                                            .border_color(t.border)
                                            .text_xs()
                                            .text_color(if can_back { t.text_primary } else { t.text_muted })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| this.go_back(cx)))
                                            .child("←"),
                                    )
                                    .child(
                                        div()
                                            .id("btn-fwd")
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .bg(t.bg_card)
                                            .border_1()
                                            .border_color(t.border)
                                            .text_xs()
                                            .text_color(if can_fwd { t.text_primary } else { t.text_muted })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx)))
                                            .child("→"),
                                    )
                                    .child(
                                        div()
                                            .id("btn-up")
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .bg(t.bg_card)
                                            .border_1()
                                            .border_color(t.border)
                                            .text_xs()
                                            .text_color(if can_up { t.text_primary } else { t.text_muted })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| this.go_up(cx)))
                                            .child("↑"),
                                    )
                                    .child(
                                        div()
                                            .id("btn-home-root")
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .bg(t.bg_card)
                                            .border_1()
                                            .border_color(t.border)
                                            .text_xs()
                                            .text_color(if can_up { t.text_primary } else { t.text_muted })
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.bg_card_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.navigate_to(NodeId::ROOT, cx);
                                            }))
                                            .child("⌂"),
                                    )
                                    .child(
                                        div()
                                            .ml_1()
                                            .flex_1()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .overflow_hidden()
                                            .children(breadcrumbs.into_iter().enumerate().map(|(bi, (nid, label))| {
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .when(bi > 0, |d| {
                                                        d.child(div().text_xs().text_color(t.text_muted).child("›"))
                                                    })
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!("crumb-{bi}")))
                                                            .px_1p5()
                                                            .py(px(2.0))
                                                            .rounded(px(4.0))
                                                            .text_xs()
                                                            .text_color(if nid == self.current_root {
                                                                t.text_primary
                                                            } else {
                                                                t.text_secondary
                                                            })
                                                            .font_weight(if nid == self.current_root {
                                                                gpui::FontWeight::SEMIBOLD
                                                            } else {
                                                                gpui::FontWeight::NORMAL
                                                            })
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(t.bg_card_hover))
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                if nid == this.current_root {
                                                                    this.copy_node_path(nid, cx);
                                                                } else {
                                                                    this.navigate_to(nid, cx);
                                                                }
                                                            }))
                                                            .child(label),
                                                    )
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .id("btn-colormode")
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .bg(t.bg_card)
                                            .border_1()
                                            .border_color(t.border)
                                            .text_xs()
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.bg_card_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.color_mode = match this.color_mode {
                                                    ColorMode::SemanticCool => ColorMode::SizeHeatCool,
                                                    ColorMode::SizeHeatCool => ColorMode::SemanticCool,
                                                };
                                                cx.notify();
                                            }))
                                            .child(match self.color_mode {
                                                ColorMode::SemanticCool => "按类型配色",
                                                ColorMode::SizeHeatCool => "按大小配色",
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("btn-depth")
                                            .px_2()
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .bg(t.bg_card)
                                            .border_1()
                                            .border_color(t.border)
                                            .text_xs()
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.bg_card_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.treemap_depth = if this.treemap_depth >= 5 {
                                                    1
                                                } else {
                                                    this.treemap_depth + 1
                                                };
                                                this.show_depth_hud(cx);
                                            }))
                                            .child(format!("显示 {} 层", self.treemap_depth)),
                                    )
                                    .child(
                                        div()
                                            .id("btn-toggle-drawer")
                                            .px_2p5()
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .bg(if self.show_dir_drawer { t.accent_soft } else { t.bg_card })
                                            .border_1()
                                            .border_color(if self.show_dir_drawer { t.accent } else { t.border })
                                            .text_xs()
                                            .text_color(if self.show_dir_drawer { t.accent } else { t.text_secondary })
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.bg_card_hover))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_dir_drawer = !this.show_dir_drawer;
                                                cx.notify();
                                            }))
                                            .child(if self.show_dir_drawer { "收起目录排行" } else { "目录排行" }),
                                    ),
                            ),
                    )
                    // Treemap Canvas + Optional Collapsible Directory Ranking Drawer
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                    // Left: GPU Rounded Treemap + Depth Wheel HUD + Floating Hover Bar
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .relative()
                            .p_2()
                            .child(treemap_el)
                            .when(
                                self.depth_hud_until.is_some_and(|d| Instant::now() < d),
                                |wrap| {
                                    let depth = self.treemap_depth;
                                    let desc = match depth {
                                        1 => "显示 1 层文件夹（仅看顶层大块）",
                                        2 => "显示 2 层文件夹（清晰概览）",
                                        3 => "显示 3 层文件夹（推荐）",
                                        4 => "显示 4 层文件夹（更细）",
                                        _ => "显示 5 层文件夹（最细）",
                                    };
                                    wrap.child(
                                        div()
                                            .absolute()
                                            .top(px(16.0))
                                            .left_0()
                                            .right_0()
                                            .flex()
                                            .justify_center()
                                            .child(
                                                div()
                                                    .px_3p5()
                                                    .py_2()
                                                    .rounded(px(10.0))
                                                    .bg(t.bg_panel)
                                                    .border_1()
                                                    .border_color(t.accent)
                                                    .shadow_lg()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2p5()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(3.0))
                                                            .children((1u8..=5).map(|lvl| {
                                                                div()
                                                                    .w(px(10.0))
                                                                    .h(px(6.0))
                                                                    .rounded(px(2.0))
                                                                    .bg(if lvl <= depth {
                                                                        t.accent
                                                                    } else {
                                                                        t.bg_input
                                                                    })
                                                            })),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(t.text_primary)
                                                            .child(desc),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(t.text_muted)
                                                            .child("· 向上滚更细 / 向下滚只看大块"),
                                                    ),
                                            ),
                                    )
                                },
                            )
                            .when_some(hover_bar_info, |wrap, (hpath, hsz)| {
                                wrap.child(
                                    div()
                                        .absolute()
                                        .bottom(px(14.0))
                                        .left(px(16.0))
                                        .right(px(16.0))
                                        .px_3()
                                        .py_1p5()
                                        .rounded(px(8.0))
                                        .bg(t.bg_panel)
                                        .border_1()
                                        .border_color(t.border_strong)
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .text_xs()
                                        .child(
                                            div()
                                                .text_color(t.text_primary)
                                                .overflow_hidden()
                                                .child(hpath),
                                        )
                                        .child(
                                            div()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(t.accent)
                                                .child(hsz),
                                        ),
                                )
                            }),
                    )
                    // Right: Optional Collapsible Directory Ranking Drawer
                    .when(self.show_dir_drawer, |row| {
                        row.child(
                        div()
                            .w(px(310.0))
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .border_l_1()
                            .border_color(t.border)
                            .bg(t.bg_panel)
                            .on_mouse_move(cx.listener(|this, _, _, cx| {
                                if this.hovered_node.is_some() {
                                    this.hovered_node = None;
                                    cx.notify();
                                }
                            }))
                            // Summary header (clean, no nested sub-tabs)
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .p_3()
                                    .border_b_1()
                                    .border_color(t.border)
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_baseline()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_base()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .child(format_bytes(cur_node.size(self.size_mode))),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.text_muted)
                                                    .child(format!(
                                                        "{} 文件 · {} 目录",
                                                        format_with_commas(cur_node.file_count as u64),
                                                        format_with_commas(cur_node.dir_count as u64)
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .h(px(6.0))
                                            .w_full()
                                            .rounded(px(3.0))
                                            .bg(t.bg_input)
                                            .overflow_hidden()
                                            .flex()
                                            .children(breakdown.iter().take(6).map(|&(cat, bytes)| {
                                                let frac = (bytes as f32 / cur_total as f32).clamp(0.01, 1.0);
                                                div()
                                                    .h_full()
                                                    .w(gpui::relative(frac))
                                                    .bg(t.category_color(cat))
                                            })),
                                    ),
                            )
                            // Scrollable Current Directory Ranking List
                            .child(
                                div()
                                    .id("sidebar-rank-list")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .child(
                                        div()
                                            .w_full()
                                            .p_2()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .children(direct_ranked.into_iter().enumerate().map(
                                            |(idx, cid)| {
                                                let cn = tree.node(cid);
                                                let sz = cn.size(self.size_mode);
                                                let pct = (sz as f32 / cur_total as f32).clamp(0.0, 1.0);
                                                let is_sel = self.selected_node == Some(cid);
                                                let is_dir = cn.is_dir();
                                                let color = match self.color_mode {
                                                    ColorMode::SemanticCool => {
                                                        t.category_color(cn.category)
                                                    }
                                                    ColorMode::SizeHeatCool => {
                                                        let (c, _) = t.cool_heat_colors(pct, is_dir);
                                                        c.into()
                                                    }
                                                };
                                                let name = tree.node_name(cid).to_string();

                                                div()
                                                    .id(SharedString::from(format!("rank-{idx}")))
                                                    .flex_shrink_0()
                                                    .px_2p5()
                                                    .py_1p5()
                                                    .rounded(px(7.0))
                                                    .bg(if is_sel { t.accent_soft } else { t.bg_panel })
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(t.bg_card_hover))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _ev: &gpui::MouseDownEvent, _, cx| {
                                                            this.context_menu = None;
                                                            if is_dir {
                                                                this.navigate_to(cid, cx);
                                                            } else {
                                                                this.selected_node = Some(cid);
                                                                cx.notify();
                                                            }
                                                        }),
                                                    )
                                                    .on_mouse_down(
                                                        MouseButton::Right,
                                                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                                            this.selected_node = Some(cid);
                                                            this.context_menu = Some(ContextMenuState {
                                                                node_id: cid,
                                                                position: ev.position,
                                                            });
                                                            cx.notify();
                                                        }),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1p5()
                                                                    .overflow_hidden()
                                                                    .child(
                                                                        div()
                                                                            .w(px(7.0))
                                                                            .h(px(7.0))
                                                                            .rounded(px(2.0))
                                                                            .bg(color),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(t.text_primary)
                                                                            .overflow_hidden()
                                                                            .child(name),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1p5()
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .text_color(t.text_secondary)
                                                                            .child(format_bytes(sz)),
                                                                    )
                                                                    .when(is_dir, |r| {
                                                                        r.child(
                                                                            div()
                                                                                .id(SharedString::from(format!("drill-{idx}")))
                                                                                .px_1p5()
                                                                                .rounded(px(4.0))
                                                                                .text_xs()
                                                                                .text_color(t.text_muted)
                                                                                .hover(|s| s.bg(t.accent_soft).text_color(t.accent))
                                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                                    this.navigate_to(cid, cx);
                                                                                }))
                                                                                .child("›"),
                                                                        )
                                                                    }),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .h(px(3.0))
                                                            .w_full()
                                                            .rounded(px(1.5))
                                                            .bg(t.bg_input)
                                                            .child(
                                                                div()
                                                                    .h_full()
                                                                    .w(gpui::relative(pct))
                                                                    .rounded(px(1.5))
                                                                    .bg(color),
                                                            ),
                                                    )
                                            },
                                        )),
                                    ),
                            )
                            // Bottom Inspector Details: STRICTLY locked to `selected_node` so buttons never jump away!
                            .child(match self.selected_node {
                                Some(nid) => {
                                    let n = tree.node(nid);
                                    let full_path = tree.full_path(nid);
                                    let path_open = full_path.clone();
                                    let in_col = self.collector.contains(&nid);
                                    let is_dir = n.is_dir();

                                    div()
                                        .p_3()
                                        .border_t_1()
                                        .border_color(t.border)
                                        .bg(t.bg_card)
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .text_color(t.text_primary)
                                                        .overflow_hidden()
                                                        .child(tree.node_name(nid).to_string()),
                                                )
                                                .child(
                                                    div()
                                                        .id("btn-clear-sel")
                                                        .px_1p5()
                                                        .rounded(px(4.0))
                                                        .text_xs()
                                                        .text_color(t.text_muted)
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.selected_node = None;
                                                            cx.notify();
                                                        }))
                                                        .child("×"),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(t.text_muted)
                                                .overflow_hidden()
                                                .child(full_path),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(t.text_secondary)
                                                .child(format!(
                                                    "实际占用 {} · 文件大小 {}",
                                                    format_bytes(n.allocated_size),
                                                    format_bytes(n.logical_size)
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_1p5()
                                                .when(is_dir && nid != self.current_root, |row| {
                                                    row.child(
                                                        div()
                                                            .id("btn-enter-dir")
                                                            .px_2()
                                                            .py_1()
                                                            .rounded(px(6.0))
                                                            .bg(t.accent)
                                                            .text_xs()
                                                            .text_color(gpui::rgb(0xFFFFFF))
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                this.navigate_to(nid, cx);
                                                            }))
                                                            .child("进入"),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .id("btn-reveal")
                                                        .px_2()
                                                        .py_1()
                                                        .rounded(px(6.0))
                                                        .bg(t.bg_input)
                                                        .border_1()
                                                        .border_color(t.border_strong)
                                                        .text_xs()
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(t.bg_card_hover))
                                                        .on_click(move |_, _, _| {
                                                            reveal_in_file_manager(&path_open);
                                                        })
                                                        .child(file_manager_name()),
                                                )
                                                .child(
                                                    div()
                                                        .id("btn-copy-path")
                                                        .px_2()
                                                        .py_1()
                                                        .rounded(px(6.0))
                                                        .bg(t.bg_input)
                                                        .border_1()
                                                        .border_color(t.border_strong)
                                                        .text_xs()
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(t.bg_card_hover))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.copy_node_path(nid, cx);
                                                        }))
                                                        .child("复制路径"),
                                                )
                                                .child(
                                                    div()
                                                        .id("btn-stage")
                                                        .px_2()
                                                        .py_1()
                                                        .rounded(px(6.0))
                                                        .bg(if in_col { t.danger_soft } else { t.accent_soft })
                                                        .text_xs()
                                                        .text_color(if in_col { t.danger } else { t.accent })
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.toggle_collector_item(nid, cx);
                                                        }))
                                                        .child(if in_col { "移出清单" } else { "+ 待清理" }),
                                                ),
                                        )
                                }
                                None => div()
                                    .p_3()
                                    .border_t_1()
                                    .border_color(t.border)
                                    .bg(t.bg_card)
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.text_muted)
                                            .child("颜色说明（左键进入文件夹 · 右键返回上级或操作）："),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap_x_3()
                                            .gap_y_1()
                                            .text_xs()
                                            .text_color(t.text_secondary)
                                            .children([
                                                (spacetopo_core::FileCategory::Executable, "程序/库"),
                                                (spacetopo_core::FileCategory::Video, "视频"),
                                                (spacetopo_core::FileCategory::Image, "图片"),
                                                (spacetopo_core::FileCategory::Archive, "镜像/压缩"),
                                                (spacetopo_core::FileCategory::Code, "代码"),
                                                (spacetopo_core::FileCategory::CacheLog, "缓存/日志"),
                                            ].into_iter().map(|(cat, lbl)| {
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .w(px(7.0))
                                                            .h(px(7.0))
                                                            .rounded(px(2.0))
                                                            .bg(t.category_color(cat)),
                                                    )
                                                    .child(lbl)
                                            })),
                                    ),
                            }),
                        )
                    }),
                    ),
                )
            })
            // 3. Bottom Lightweight Collapsible Collector & Status Bar
            .child(
                div()
                    .border_t_1()
                    .border_color(t.border)
                    .bg(t.bg_panel)
                    .flex()
                    .flex_col()
                    .when(self.collector_expanded && !self.collector.is_empty(), |col| {
                        col.child(
                            div()
                                .max_h(px(130.0))
                                .p_2p5()
                                .border_b_1()
                                .border_color(t.border)
                                .bg(t.bg_card)
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .children(collector_items_display.into_iter().enumerate().map(
                                    |(ci, (cid, path, sz_str))| {
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_xs()
                                            .child(
                                                div()
                                                    .text_color(t.text_primary)
                                                    .overflow_hidden()
                                                    .child(path),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(div().text_color(t.text_secondary).child(sz_str))
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!("rm-col-{ci}")))
                                                            .px_1p5()
                                                            .rounded(px(4.0))
                                                            .text_color(t.danger)
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                this.toggle_collector_item(cid, cx);
                                                            }))
                                                            .child("×"),
                                                    ),
                                            )
                                    },
                                )),
                        )
                    })
                    .child(
                        div()
                            .h(px(34.0))
                            .px_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("btn-toggle-collector")
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(5.0))
                                            .bg(if self.collector.is_empty() {
                                                t.bg_input
                                            } else {
                                                t.danger_soft
                                            })
                                            .text_color(if self.collector.is_empty() {
                                                t.text_secondary
                                            } else {
                                                t.danger
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.collector_expanded = !this.collector_expanded;
                                                cx.notify();
                                            }))
                                            .child(format!(
                                                "待清理清单 ({}) · 预计释放 {}",
                                                self.collector.len(),
                                                format_bytes(collector_total_bytes)
                                            )),
                                    )
                                    .when(!self.collector.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .id("btn-recycle-all")
                                                .px_2p5()
                                                .py(px(2.0))
                                                .rounded(px(5.0))
                                                .bg(t.danger)
                                                .text_color(gpui::rgb(0xFFFFFF))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.recycle_collector(cx);
                                                }))
                                                .child(format!("安全移入{}", trash_name())),
                                        )
                                    })
                                    .when_some(self.status_message.clone(), |row, msg| {
                                        row.child(
                                            div()
                                                .max_w(px(420.0))
                                                .overflow_hidden()
                                                .text_color(t.accent)
                                                .child(msg),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_color(t.text_muted)
                                    .child(format!(
                                        "{} · 用时 {:.2}s · 共 {} 项{}",
                                        tree.scan_engine.label(),
                                        tree.scan_duration_ms as f64 / 1000.0,
                                        format_with_commas(tree.nodes.len() as u64),
                                        if tree.hardlink_dedup_bytes > 0 {
                                            format!(
                                                " · 已排除重复计入 {}",
                                                format_bytes(tree.hardlink_dedup_bytes)
                                            )
                                        } else {
                                            String::new()
                                        }
                                    )),
                            ),
                    ),
            )
            // 4. Floating macOS-style Context Menu overlay
            .when_some(context_menu_state, |root_div, menu| {
                let mn = tree.node(menu.node_id);
                let is_dir = mn.is_dir();
                let full_path = tree.full_path(menu.node_id);
                let open_path = full_path.clone();
                let rescan_path = if is_dir {
                    full_path.clone()
                } else if !mn.parent.is_none() {
                    tree.full_path(mn.parent)
                } else {
                    full_path.clone()
                };
                let in_col = self.collector.contains(&menu.node_id);
                let nid = menu.node_id;
                let mx = f32::from(menu.position.x).clamp(8.0, 1020.0);
                let my = f32::from(menu.position.y).clamp(8.0, 560.0);

                root_div.child(
                    div()
                        .id("ctx-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.context_menu = None;
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                this.context_menu = None;
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(mx))
                                .top(px(my))
                                .w(px(210.0))
                                .p_1p5()
                                .rounded(px(10.0))
                                .bg(t.bg_card)
                                .border_1()
                                .border_color(t.border_strong)
                                .shadow_lg()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .px_2p5()
                                        .py_1()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(t.text_muted)
                                        .overflow_hidden()
                                        .child(format!(
                                            "{} ({})",
                                            tree.node_name(nid),
                                            format_bytes(mn.size(self.size_mode))
                                        )),
                                )
                                .when(can_up, |m| {
                                    m.child(
                                        div()
                                            .id("ctx-up")
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(px(6.0))
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(t.accent)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.accent_soft))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    this.context_menu = None;
                                                    this.go_up(cx);
                                                }),
                                            )
                                            .child("↑ 返回上一级"),
                                    )
                                })
                                .when(is_dir && nid != self.current_root, |m| {
                                    m.child(
                                        div()
                                            .id("ctx-enter")
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(px(6.0))
                                            .text_xs()
                                            .text_color(t.text_primary)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.bg_card_hover))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.context_menu = None;
                                                    this.navigate_to(nid, cx);
                                                }),
                                            )
                                            .child("进入此目录"),
                                    )
                                })
                                .child(
                                    div()
                                        .id("ctx-reveal")
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(px(6.0))
                                        .text_xs()
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(t.bg_card_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.context_menu = None;
                                                reveal_in_file_manager(&open_path);
                                                cx.notify();
                                            }),
                                        )
                                        .child(format!("在{}中定位", file_manager_name())),
                                )
                                .child(
                                    div()
                                        .id("ctx-copy")
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(px(6.0))
                                        .text_xs()
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(t.bg_card_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.context_menu = None;
                                                this.copy_node_path(nid, cx);
                                            }),
                                        )
                                        .child("复制完整路径"),
                                )
                                .child(
                                    div()
                                        .id("ctx-rescan")
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(px(6.0))
                                        .text_xs()
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(t.bg_card_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.context_menu = None;
                                                this.start_scan(
                                                    rescan_path.clone(),
                                                    ScanPreference::ForceWalk,
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child("重新扫描此目录"),
                                )
                                .child(div().h(px(1.0)).my_1().bg(t.border))
                                .child(
                                    div()
                                        .id("ctx-stage")
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(px(6.0))
                                        .text_xs()
                                        .text_color(if in_col { t.danger } else { t.accent })
                                        .cursor_pointer()
                                        .hover(|s| s.bg(if in_col { t.danger_soft } else { t.accent_soft }))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.context_menu = None;
                                                this.toggle_collector_item(nid, cx);
                                            }),
                                        )
                                        .child(if in_col { "移出待清理清单" } else { "+ 加入待清理清单" }),
                                ),
                        ),
                )
            })
    }
    fn render_custom_titlebar(&self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let is_max = window.is_maximized();
        let elevated = self.elevated;
        let mac = is_macos();

        div()
            .h(px(36.0))
            .w_full()
            .bg(t.bg_panel)
            .border_b_1()
            .border_color(t.border)
            .flex()
            .items_center()
            .justify_between()
            // Left + center draggable area (leaves room for native macOS traffic lights when on macOS)
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .pl(if mac { px(76.0) } else { px(12.0) })
                    .pr_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .window_control_area(gpui::WindowControlArea::Drag)
                    .child(
                        div()
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(4.0))
                            .bg(gpui::rgb(0xFFFFFF))
                            .p(px(2.0))
                            .flex()
                            .gap(px(1.5))
                            .child(div().w(px(5.0)).h_full().rounded(px(1.5)).bg(gpui::rgb(0x4FA8FF)))
                            .child(
                                div()
                                    .flex_1()
                                    .h_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .child(div().w_full().flex_1().rounded(px(1.0)).bg(gpui::rgb(0xFF8F7A)))
                                    .child(div().w_full().flex_1().rounded(px(1.0)).bg(gpui::rgb(0x4ED4B5))),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child("SpaceTopo"),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(if mac || elevated { t.accent_soft } else { t.bg_input })
                            .text_xs()
                            .text_color(if mac || elevated { t.accent } else { t.text_muted })
                            .child(if mac {
                                "APFS 极速"
                            } else if elevated {
                                "极速模式"
                            } else {
                                "普通模式"
                            }),
                    ),
            )
            // Right native-feel window control buttons (Windows only; macOS uses native traffic lights)
            .when(!mac, |bar| {
                bar.child(
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .id("win-min")
                                .w(px(44.0))
                                .h_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(t.text_secondary)
                                .cursor_pointer()
                                .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.minimize_window();
                                })
                                .child("—"),
                        )
                        .child(
                            div()
                                .id("win-max")
                                .w(px(44.0))
                                .h_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(t.text_secondary)
                                .cursor_pointer()
                                .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.zoom_window();
                                })
                                .child(if is_max { "❐" } else { "□" }),
                        )
                        .child(
                            div()
                                .id("win-close")
                                .w(px(46.0))
                                .h_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_sm()
                                .text_color(t.text_secondary)
                                .cursor_pointer()
                                .hover(|s| s.bg(gpui::rgb(0xE81123)).text_color(gpui::rgb(0xFFFFFF)))
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.remove_window();
                                })
                                .child("×"),
                        ),
                )
            })
    }
}

impl Render for SpaceTopoApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let titlebar = self.render_custom_titlebar(window, cx);
        let content = match self.view_mode.clone() {
            ViewMode::Dashboard => self.render_dashboard(cx).into_any_element(),
            ViewMode::Scanning(target) => self.render_scanning(&target, window, cx).into_any_element(),
            ViewMode::Analyzer => self.render_analyzer(cx).into_any_element(),
        };

        div()
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(self.theme.bg_app)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(titlebar)
            .child(div().flex_1().min_h_0().w_full().child(content))
    }
}

fn format_with_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn parse_auto_scan_arg() -> Option<Vec<String>> {
    let args: Vec<String> = std::env::args().collect();
    for i in 1..args.len() {
        if args[i] == "--scan" && i + 1 < args.len() {
            let cleaned = args[i + 1].trim().trim_matches('"');
            let list: Vec<String> = cleaned
                .split(',')
                .map(|s| s.trim().trim_matches('"').to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !list.is_empty() {
                return Some(list);
            }
        }
    }
    None
}

fn main() {
    let auto_scan = parse_auto_scan_arg();

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("SpaceTopo".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(Point::new(px(12.0), px(12.0))),
                }),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| SpaceTopoApp::new(cx, auto_scan.clone())),
        )
        .detach();
        cx.activate(true);
    });
}
