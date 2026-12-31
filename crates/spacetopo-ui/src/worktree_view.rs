use std::collections::HashSet;
use std::rc::Rc;

use gpui::{Context, IntoElement, SharedString, Window, div, prelude::*, px};
use spacetopo_core::{GitRepoGroup, NodeId, WorktreeReport, format_bytes, format_relative_age};
use spacetopo_platform::reveal_in_file_manager;

use crate::theme::Theme;

pub enum WorktreeAction {
    SelectRepo(String), // main_path
    LocateInTreemap(NodeId),
    ToggleSelectPath(String),
    SelectRepoAll(String),
    SelectRepoStaleDays(String, i64),
    ClearRepoSelection(String),
    ClearAllSelection,
    ToggleOnlyWithWorktrees,
    ToggleSortByWorktree,
    CopySelectedPrompt,
}

#[allow(clippy::too_many_arguments)]
pub fn render_worktree_page<V: 'static>(
    report: &WorktreeReport,
    only_with_worktrees: bool,
    sort_by_worktree: bool,
    active_repo_path: Option<&str>,
    selected_paths: &HashSet<String>,
    theme: Theme,
    on_action: impl Fn(WorktreeAction, &mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let t = theme;
    let on_action = Rc::new(on_action);

    let mut visible_repos: Vec<GitRepoGroup> = report
        .repos
        .iter()
        .filter(|r| !only_with_worktrees || !r.worktrees.is_empty())
        .cloned()
        .collect();

    if sort_by_worktree {
        visible_repos.sort_unstable_by(|a, b| {
            b.worktree_total_bytes
                .cmp(&a.worktree_total_bytes)
                .then_with(|| b.combined_bytes().cmp(&a.combined_bytes()))
        });
    } else {
        visible_repos.sort_unstable_by(|a, b| b.combined_bytes().cmp(&a.combined_bytes()));
    }

    let active_repo = active_repo_path
        .and_then(|p| visible_repos.iter().find(|r| r.main_path == p))
        .or_else(|| visible_repos.first())
        .cloned();
    let active_main_path = active_repo
        .as_ref()
        .map(|r| r.main_path.clone())
        .unwrap_or_default();

    let combined_all = report
        .total_main_bytes
        .saturating_add(report.total_worktree_bytes)
        .max(1);
    let wt_share_pct = (report.total_worktree_bytes as f64 / combined_all as f64) * 100.0;
    let total_sel_count = selected_paths.len();

    let act_toggle = on_action.clone();
    let act_sort = on_action.clone();
    let act_master = on_action.clone();
    let act_detail = on_action.clone();
    let act_copy = on_action.clone();
    let act_clear_all = on_action.clone();

    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(t.bg_app)
        .text_color(t.text_primary)
        // 1. Compact Top KPI Strip
        .child(
            div()
                .flex_shrink_0()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(t.border)
                .flex()
                .gap_2p5()
                .child(kpi_card(
                    t,
                    "含 Worktree 的 Git 项目",
                    format!("{} / {}", report.repos_with_worktrees, report.total_repo_count),
                    format!("共 {} 个衍生 Worktree", report.total_worktree_count),
                    t.accent,
                ))
                .child(kpi_card(
                    t,
                    "主仓库总占用",
                    format_bytes(report.total_main_bytes),
                    "所有 Git 主项目合计".to_string(),
                    gpui::rgb(0x3B82F6),
                ))
                .child(kpi_card(
                    t,
                    "Worktree 额外占用",
                    format_bytes(report.total_worktree_bytes),
                    format!("占 Git 总空间 {:.1}%", wt_share_pct),
                    gpui::rgb(0x2DD4BF),
                ))
                .child(kpi_card(
                    t,
                    "Worktree 内可重建缓存",
                    format_bytes(report.total_worktree_cache_bytes),
                    "target / node_modules / .venv 等".to_string(),
                    gpui::rgb(0x818CF8),
                )),
        )
        // 2. Master-Detail Split Body
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                // Left Master Pane: Git Main Projects List
                .child(
                    div()
                        .w(px(380.0))
                        .h_full()
                        .flex_shrink_0()
                        .bg(t.bg_panel)
                        .border_r_1()
                        .border_color(t.border)
                        .flex()
                        .flex_col()
                        // Filter & sort bar
                        .child(
                            div()
                                .flex_shrink_0()
                                .p_2p5()
                                .border_b_1()
                                .border_color(t.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .id("btn-wt-only")
                                        .px_2p5()
                                        .py_1()
                                        .rounded(px(6.0))
                                        .bg(if only_with_worktrees { t.accent_soft } else { t.bg_card })
                                        .border_1()
                                        .border_color(if only_with_worktrees { t.accent } else { t.border })
                                        .text_xs()
                                        .text_color(if only_with_worktrees { t.accent } else { t.text_secondary })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            act_toggle(WorktreeAction::ToggleOnlyWithWorktrees, this, window, cx);
                                        }))
                                        .child(if only_with_worktrees {
                                            format!("仅含 Worktree ({})", report.repos_with_worktrees)
                                        } else {
                                            format!("全部项目 ({})", report.total_repo_count)
                                        }),
                                )
                                .child(
                                    div()
                                        .id("btn-wt-sort")
                                        .px_2()
                                        .py_1()
                                        .rounded(px(6.0))
                                        .bg(t.bg_card)
                                        .border_1()
                                        .border_color(t.border)
                                        .text_xs()
                                        .text_color(t.text_secondary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            act_sort(WorktreeAction::ToggleSortByWorktree, this, window, cx);
                                        }))
                                        .child(if sort_by_worktree {
                                            "排序: Worktree ↓"
                                        } else {
                                            "排序: 总占用 ↓"
                                        }),
                                ),
                        )
                        // Scrollable Master Project List
                        .child(
                            div()
                                .id("wt-master-scroll")
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_y_scroll()
                                .child(
                                    div()
                                        .w_full()
                                        .p_2()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .children(visible_repos.iter().enumerate().map(|(ri, repo)| {
                                            let is_active = repo.main_path == active_main_path;
                                            let combined = repo.combined_bytes().max(1);
                                            let main_frac =
                                                (repo.main_bytes as f32 / combined as f32).clamp(0.0, 1.0);
                                            let wt_frac = (repo.worktree_total_bytes as f32
                                                / combined as f32)
                                                .clamp(0.0, 1.0);
                                            let sel_in_repo = repo
                                                .worktrees
                                                .iter()
                                                .filter(|w| selected_paths.contains(&w.path))
                                                .count();
                                            let mp = repo.main_path.clone();
                                            let a = act_master.clone();

                                            div()
                                                .id(SharedString::from(format!("wt-repo-item-{ri}")))
                                                .flex_shrink_0()
                                                .w_full()
                                                .px_2p5()
                                                .py_2()
                                                .rounded(px(8.0))
                                                .bg(if is_active { t.accent_soft } else { t.bg_panel })
                                                .border_1()
                                                .border_color(if is_active { t.accent } else { t.bg_panel })
                                                .flex()
                                                .flex_col()
                                                .gap_1p5()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(if is_active { t.accent_soft } else { t.bg_card_hover }))
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    a(WorktreeAction::SelectRepo(mp.clone()), this, window, cx);
                                                }))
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
                                                                        .text_xs()
                                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                                        .text_color(t.text_primary)
                                                                        .overflow_hidden()
                                                                        .child(repo.repo_name.clone()),
                                                                )
                                                                .when(!repo.worktrees.is_empty(), |r| {
                                                                    r.child(
                                                                        div()
                                                                            .px_1p5()
                                                                            .rounded(px(999.0))
                                                                            .bg(gpui::rgba(0x2DD4BF22))
                                                                            .text_xs()
                                                                            .text_color(gpui::rgb(0x2DD4BF))
                                                                            .child(format!("{}", repo.worktrees.len())),
                                                                    )
                                                                })
                                                                .when(sel_in_repo > 0, |r| {
                                                                    r.child(
                                                                        div()
                                                                            .px_1p5()
                                                                            .rounded(px(999.0))
                                                                            .bg(t.accent)
                                                                            .text_xs()
                                                                            .text_color(gpui::rgb(0xFFFFFF))
                                                                            .child(format!("已选 {sel_in_repo}")),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                                .text_color(t.text_primary)
                                                                .child(format_bytes(repo.combined_bytes())),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .text_xs()
                                                        .child(
                                                            div()
                                                                .text_color(gpui::rgb(0x60A5FA))
                                                                .child(format!("主 {}", format_bytes(repo.main_bytes))),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_color(gpui::rgb(0x2DD4BF))
                                                                .child(format!(
                                                                    "WT {} ({:.0}%)",
                                                                    format_bytes(repo.worktree_total_bytes),
                                                                    wt_frac * 100.0
                                                                )),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .h(px(4.0))
                                                        .w_full()
                                                        .rounded(px(2.0))
                                                        .bg(t.bg_input)
                                                        .overflow_hidden()
                                                        .flex()
                                                        .when(main_frac > 0.0, |b| {
                                                            b.child(
                                                                div()
                                                                    .h_full()
                                                                    .w(gpui::relative(main_frac))
                                                                    .bg(gpui::rgb(0x3B82F6)),
                                                            )
                                                        })
                                                        .when(wt_frac > 0.0, |b| {
                                                            b.child(
                                                                div()
                                                                    .h_full()
                                                                    .w(gpui::relative(wt_frac))
                                                                    .bg(gpui::rgb(0x2DD4BF)),
                                                            )
                                                        }),
                                                )
                                        })),
                                ),
                        ),
                )
                // Right Detail Pane: Selected Project Overview + Worktrees List
                .child(match active_repo {
                    Some(repo) => {
                        let combined = repo.combined_bytes().max(1);
                        let main_frac = (repo.main_bytes as f32 / combined as f32).clamp(0.0, 1.0);
                        let wt_frac =
                            (repo.worktree_total_bytes as f32 / combined as f32).clamp(0.0, 1.0);
                        let mp_all = repo.main_path.clone();
                        let mp_stale = repo.main_path.clone();
                        let mp_clear = repo.main_path.clone();
                        let main_open = repo.main_path.clone();
                        let main_node = repo.main_node;

                        let a_loc_main = act_detail.clone();
                        let a_all = act_detail.clone();
                        let a_stale = act_detail.clone();
                        let a_clr = act_detail.clone();
                        let a_rows = act_detail.clone();

                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            // Project overview header
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_5()
                                    .py_4()
                                    .bg(t.bg_card)
                                    .border_b_1()
                                    .border_color(t.border)
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1()
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .text_base()
                                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                                    .child(repo.repo_name.clone()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .px_2()
                                                                    .py(px(1.0))
                                                                    .rounded(px(999.0))
                                                                    .bg(gpui::rgba(0x2DD4BF22))
                                                                    .text_xs()
                                                                    .text_color(gpui::rgb(0x2DD4BF))
                                                                    .child(format!("{} 个 Worktree", repo.worktrees.len())),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(t.text_muted)
                                                            .overflow_hidden()
                                                            .child(format!(
                                                                "主仓库：{}  ·  最近活跃：{}",
                                                                repo.main_path,
                                                                format_relative_age(repo.main_last_modified_ts)
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .when_some(main_node, |r, nid| {
                                                        r.child(
                                                            div()
                                                                .id("wt-detail-main-loc")
                                                                .px_2p5()
                                                                .py_1()
                                                                .rounded(px(6.0))
                                                                .bg(t.bg_input)
                                                                .border_1()
                                                                .border_color(t.border)
                                                                .text_xs()
                                                                .text_color(t.text_secondary)
                                                                .cursor_pointer()
                                                                .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                                    a_loc_main(WorktreeAction::LocateInTreemap(nid), this, window, cx);
                                                                }))
                                                                .child("定位空间地图"),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .id("wt-detail-main-open")
                                                            .px_2p5()
                                                            .py_1()
                                                            .rounded(px(6.0))
                                                            .bg(t.bg_input)
                                                            .border_1()
                                                            .border_color(t.border)
                                                            .text_xs()
                                                            .text_color(t.text_secondary)
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                                            .on_click(move |_, _, _| {
                                                                reveal_in_file_manager(&main_open);
                                                            })
                                                            .child("打开文件夹"),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .text_xs()
                                                    .child(
                                                        div()
                                                            .text_color(gpui::rgb(0x60A5FA))
                                                            .child(format!(
                                                                "主仓库 {}（缓存 {}）",
                                                                format_bytes(repo.main_bytes),
                                                                format_bytes(repo.main_cache_bytes)
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                                            .text_color(gpui::rgb(0x2DD4BF))
                                                            .child(format!(
                                                                "Worktree 合计 {}（占 {:.0}%）",
                                                                format_bytes(repo.worktree_total_bytes),
                                                                wt_frac * 100.0
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                                            .text_color(t.text_primary)
                                                            .child(format!("总计 {}", format_bytes(repo.combined_bytes()))),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .h(px(7.0))
                                                    .w_full()
                                                    .rounded(px(4.0))
                                                    .bg(t.bg_input)
                                                    .overflow_hidden()
                                                    .flex()
                                                    .when(main_frac > 0.0, |b| {
                                                        b.child(
                                                            div()
                                                                .h_full()
                                                                .w(gpui::relative(main_frac))
                                                                .bg(gpui::rgb(0x3B82F6)),
                                                        )
                                                    })
                                                    .when(wt_frac > 0.0, |b| {
                                                        b.child(
                                                            div()
                                                                .h_full()
                                                                .w(gpui::relative(wt_frac))
                                                                .bg(gpui::rgb(0x2DD4BF)),
                                                        )
                                                    }),
                                            ),
                                    ),
                            )
                            // Detail operations toolbar
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_5()
                                    .py_2p5()
                                    .bg(t.bg_panel)
                                    .border_b_1()
                                    .border_color(t.border)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .id("btn-wt-repo-all")
                                                    .px_2p5()
                                                    .py_1()
                                                    .rounded(px(6.0))
                                                    .bg(t.bg_card)
                                                    .border_1()
                                                    .border_color(t.border)
                                                    .text_xs()
                                                    .text_color(t.text_secondary)
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        a_all(WorktreeAction::SelectRepoAll(mp_all.clone()), this, window, cx);
                                                    }))
                                                    .child("全选本项目"),
                                            )
                                            .child(
                                                div()
                                                    .id("btn-wt-repo-stale")
                                                    .px_2p5()
                                                    .py_1()
                                                    .rounded(px(6.0))
                                                    .bg(t.bg_card)
                                                    .border_1()
                                                    .border_color(t.border)
                                                    .text_xs()
                                                    .text_color(t.text_secondary)
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        a_stale(WorktreeAction::SelectRepoStaleDays(mp_stale.clone(), 7), this, window, cx);
                                                    }))
                                                    .child("勾选 7 天以上未动"),
                                            )
                                            .child(
                                                div()
                                                    .id("btn-wt-repo-clear")
                                                    .px_2p5()
                                                    .py_1()
                                                    .rounded(px(6.0))
                                                    .bg(t.bg_card)
                                                    .border_1()
                                                    .border_color(t.border)
                                                    .text_xs()
                                                    .text_color(t.text_secondary)
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        a_clr(WorktreeAction::ClearRepoSelection(mp_clear.clone()), this, window, cx);
                                                    }))
                                                    .child("清空本项目"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .when(total_sel_count > 0, |r| {
                                                r.child(
                                                    div()
                                                        .id("btn-wt-clear-all")
                                                        .px_2()
                                                        .py_1()
                                                        .rounded(px(6.0))
                                                        .text_xs()
                                                        .text_color(t.text_muted)
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                                        .on_click(cx.listener(move |this, _, window, cx| {
                                                            act_clear_all(WorktreeAction::ClearAllSelection, this, window, cx);
                                                        }))
                                                        .child("清空全部勾选"),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .id("btn-wt-copy-prompt")
                                                    .px_3p5()
                                                    .py_1p5()
                                                    .rounded(px(7.0))
                                                    .bg(if total_sel_count > 0 { t.accent } else { t.bg_input })
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(if total_sel_count > 0 {
                                                        gpui::rgb(0xFFFFFF)
                                                    } else {
                                                        t.text_muted
                                                    })
                                                    .cursor_pointer()
                                                    .when(total_sel_count > 0, |btn| {
                                                        btn.hover(|s| s.opacity(0.92)).on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                act_copy(WorktreeAction::CopySelectedPrompt, this, window, cx);
                                                            },
                                                        ))
                                                    })
                                                    .child(format!("复制 AI 清理提示词（已选 {total_sel_count} 项）")),
                                            ),
                                    ),
                            )
                            // Scrollable Worktrees List for selected repo
                            .child(
                                div()
                                    .id("wt-detail-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .overflow_y_scroll()
                                    .child(
                                        div()
                                            .w_full()
                                            .px_5()
                                            .py_3p5()
                                            .flex()
                                            .flex_col()
                                            .gap_2()
                                            .when(repo.worktrees.is_empty(), |col| {
                                                col.child(
                                                    div()
                                                        .p_8()
                                                        .rounded(px(10.0))
                                                        .bg(t.bg_card)
                                                        .border_1()
                                                        .border_color(t.border)
                                                        .flex()
                                                        .justify_center()
                                                        .text_xs()
                                                        .text_color(t.text_muted)
                                                        .child("该项目目前没有衍生 Git Worktree。"),
                                                )
                                            })
                                            .children(repo.worktrees.into_iter().enumerate().map(|(wi, wt)| {
                                                let wt_nid = wt.node_id;
                                                let wt_path_chk = wt.path.clone();
                                                let wt_path_open = wt.path.clone();
                                                let is_checked = selected_paths.contains(&wt.path);
                                                let a_chk = a_rows.clone();
                                                let a_loc = a_rows.clone();

                                                div()
                                                    .flex_shrink_0()
                                                    .w_full()
                                                    .px_3p5()
                                                    .py_3()
                                                    .rounded(px(10.0))
                                                    .bg(if is_checked { t.accent_soft } else { t.bg_card })
                                                    .border_1()
                                                    .border_color(if is_checked { t.accent } else { t.border })
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_3()
                                                    .text_xs()
                                                    .hover(|s| s.bg(if is_checked { t.accent_soft } else { t.bg_card_hover }))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2p5()
                                                            .overflow_hidden()
                                                            .child(
                                                                div()
                                                                    .id(SharedString::from(format!("wt-dchk-{wi}")))
                                                                    .w(px(16.0))
                                                                    .h(px(16.0))
                                                                    .rounded(px(4.0))
                                                                    .bg(if is_checked { t.accent } else { t.bg_input })
                                                                    .border_1()
                                                                    .border_color(if is_checked { t.accent } else { t.border_strong })
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .text_color(gpui::rgb(0xFFFFFF))
                                                                    .cursor_pointer()
                                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                                        a_chk(
                                                                            WorktreeAction::ToggleSelectPath(wt_path_chk.clone()),
                                                                            this,
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    }))
                                                                    .child(if is_checked { "✓" } else { "" }),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .flex_col()
                                                                    .gap_1()
                                                                    .overflow_hidden()
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_1p5()
                                                                            .child(
                                                                                div()
                                                                                    .px_1p5()
                                                                                    .py(px(1.0))
                                                                                    .rounded(px(4.0))
                                                                                    .bg(gpui::rgba(0x2DD4BF22))
                                                                                    .text_color(gpui::rgb(0x2DD4BF))
                                                                                    .child(wt.branch.clone()),
                                                                            )
                                                                            .when_some(wt.agent_tag, |r, tag| {
                                                                                r.child(
                                                                                    div()
                                                                                        .px_1p5()
                                                                                        .py(px(1.0))
                                                                                        .rounded(px(4.0))
                                                                                        .bg(gpui::rgba(0x818CF826))
                                                                                        .text_color(gpui::rgb(0xA5B4FC))
                                                                                        .child(tag),
                                                                                )
                                                                            })
                                                                            .when(wt.cross_disk, |r| {
                                                                                r.child(
                                                                                    div()
                                                                                        .px_1p5()
                                                                                        .py(px(1.0))
                                                                                        .rounded(px(4.0))
                                                                                        .bg(gpui::rgba(0xF59E0B22))
                                                                                        .text_color(gpui::rgb(0xF59E0B))
                                                                                        .child("跨盘未扫描"),
                                                                                )
                                                                            }),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_color(t.text_secondary)
                                                                            .overflow_hidden()
                                                                            .child(wt.path.clone()),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_3()
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .flex_col()
                                                                    .items_end()
                                                                    .child(
                                                                        div()
                                                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                                                            .text_color(t.text_primary)
                                                                            .child(if wt.cross_disk {
                                                                                "—".to_string()
                                                                            } else {
                                                                                format_bytes(wt.total_bytes)
                                                                            }),
                                                                    )
                                                                    .when(!wt.cross_disk && wt.cache_bytes > 0, |c| {
                                                                        c.child(
                                                                            div()
                                                                                .text_color(gpui::rgb(0xA5B4FC))
                                                                                .child(format!("缓存 {}", format_bytes(wt.cache_bytes))),
                                                                        )
                                                                    }),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_color(t.text_muted)
                                                                    .child(if wt.cross_disk {
                                                                        "跨盘".to_string()
                                                                    } else {
                                                                        format_relative_age(wt.last_modified_ts)
                                                                    }),
                                                            )
                                                            .when(!wt_nid.is_none(), |r| {
                                                                r.child(
                                                                    div()
                                                                        .id(SharedString::from(format!("wt-dloc-{wi}")))
                                                                        .px_2()
                                                                        .py_1()
                                                                        .rounded(px(5.0))
                                                                        .bg(t.bg_input)
                                                                        .border_1()
                                                                        .border_color(t.border)
                                                                        .text_color(t.text_secondary)
                                                                        .cursor_pointer()
                                                                        .hover(|s| s.bg(t.accent_soft).text_color(t.accent))
                                                                        .on_click(cx.listener(move |this, _, window, cx| {
                                                                            a_loc(WorktreeAction::LocateInTreemap(wt_nid), this, window, cx);
                                                                        }))
                                                                        .child("定位"),
                                                                )
                                                            })
                                                            .child(
                                                                div()
                                                                    .id(SharedString::from(format!("wt-dopen-{wi}")))
                                                                    .px_2()
                                                                    .py_1()
                                                                    .rounded(px(5.0))
                                                                    .bg(t.bg_input)
                                                                    .border_1()
                                                                    .border_color(t.border)
                                                                    .text_color(t.text_secondary)
                                                                    .cursor_pointer()
                                                                    .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                                                    .on_click(move |_, _, _| {
                                                                        reveal_in_file_manager(&wt_path_open);
                                                                    })
                                                                    .child("打开"),
                                                            ),
                                                    )
                                            })),
                                    ),
                            )
                    }
                    None => div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .text_color(t.text_muted)
                        .child("当前扫描范围内未发现 Git 仓库"),
                }),
        )
}

/// Builds a clean, task-focused AI Agent cleanup prompt with NO size/cache noise.
pub fn build_clean_worktree_prompt(
    report: &WorktreeReport,
    selected_paths: &HashSet<String>,
) -> String {
    let mut lines = vec![
        "请帮我检查并安全清理以下 Git Worktree：".to_string(),
        String::new(),
    ];
    for repo in &report.repos {
        let matched: Vec<_> = repo
            .worktrees
            .iter()
            .filter(|w| selected_paths.contains(&w.path))
            .collect();
        if matched.is_empty() {
            continue;
        }
        lines.push(format!("### {}", repo.repo_name));
        lines.push(format!("- 主仓库：`{}`", repo.main_path));
        lines.push("- 待检查 Worktree：".to_string());
        for w in matched {
            lines.push(format!("  - `{}`（分支：`{}`）", w.path, w.branch));
        }
        lines.push(String::new());
    }
    lines.push("请按以下步骤处理：".to_string());
    lines.push("1. 逐一检查每个 Worktree 的 `git status`、未跟踪文件，以及对应分支是否已合并到主分支。".to_string());
    lines.push("2. 按状态分组汇报给我确认：哪些工作区干净且已合并（可直接移除），哪些仍有未提交改动或未合并提交（请简要说明改动内容，勿直接删除）。".to_string());
    lines.push("3. 经我确认后再执行 `git worktree remove` 和 `git worktree prune`。".to_string());
    lines.join("\n")
}

fn kpi_card(
    t: Theme,
    title: &'static str,
    value: String,
    subtitle: String,
    accent: gpui::Rgba,
) -> impl IntoElement {
    div()
        .flex_1()
        .px_3p5()
        .py_2p5()
        .rounded(px(10.0))
        .bg(t.bg_card)
        .border_1()
        .border_color(t.border)
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .child(div().text_xs().text_color(t.text_muted).child(title))
                .child(div().text_xs().text_color(t.text_secondary).child(subtitle)),
        )
        .child(
            div()
                .text_lg()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(accent)
                .child(value),
        )
}
