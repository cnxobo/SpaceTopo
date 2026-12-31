use std::collections::HashSet;
use std::rc::Rc;

use gpui::{Context, IntoElement, SharedString, Window, div, prelude::*, px};
use spacetopo_core::{DuplicateReport, NodeId, format_bytes, format_relative_age};
use spacetopo_platform::reveal_in_file_manager;

use crate::theme::Theme;

pub enum DuplicateAction {
    SetThresholdMB(u64),
    ToggleQuickMode,
    ToggleExcludeWorktrees,
    OpenWorktreePage,
    StartScan,
    SmartSelectRedundant,
    ClearSelection,
    ToggleSelectNode(NodeId),
    StageSelectedToCollector,
    LocateInTreemap(NodeId),
}

#[allow(clippy::too_many_arguments)]
pub fn render_duplicates_page<V: 'static>(
    report: Option<&DuplicateReport>,
    scanning: bool,
    min_mb: u64,
    quick_mode: bool,
    exclude_worktrees: bool,
    worktree_count: usize,
    selected_nodes: &HashSet<NodeId>,
    theme: Theme,
    on_action: impl Fn(DuplicateAction, &mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let t = theme;
    let on_action = Rc::new(on_action);

    let (group_cnt, file_cnt, wasted_bytes, elapsed_ms, excl_wt_files, excl_wt_bytes) = match report {
        Some(r) => (
            r.groups.len(),
            r.total_files,
            r.total_wasted_bytes,
            r.elapsed_ms,
            r.excluded_worktree_files,
            r.excluded_worktree_bytes,
        ),
        None => (0, 0, 0, 0, 0, 0),
    };

    let (sel_cnt, sel_bytes) = match report {
        Some(r) => {
            let mut cnt = 0usize;
            let mut bytes = 0u64;
            for g in &r.groups {
                for c in &g.copies {
                    if selected_nodes.contains(&c.node_id) {
                        cnt += 1;
                        bytes = bytes.saturating_add(g.unit_bytes);
                    }
                }
            }
            (cnt, bytes)
        }
        None => (0, 0),
    };

    let act_thresh = on_action.clone();
    let act_quick = on_action.clone();
    let act_excl_wt = on_action.clone();
    let act_open_wt = on_action.clone();
    let act_scan = on_action.clone();
    let act_smart = on_action.clone();
    let act_clear = on_action.clone();
    let act_stage = on_action.clone();
    let act_rows = on_action.clone();

    div()
        .id("duplicates-scroll-page")
        .size_full()
        .overflow_y_scroll()
        .bg(t.bg_app)
        .text_color(t.text_primary)
        .child(
            div()
                .w_full()
                .px_6()
                .py_5()
                .flex()
                .flex_col()
                .gap_5()
                // 1. Top 3 KPI cards
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .gap_3()
                .child(kpi_card(
                    t,
                    "发现重复文件组",
                    format!("{group_cnt} 组"),
                    if report.is_some() {
                        format!(
                            "{} · 用时 {:.2}s",
                            if quick_mode {
                                "极速 5 点采样比对"
                            } else {
                                "内容逐字节比对一致"
                            },
                            elapsed_ms as f64 / 1000.0
                        )
                    } else {
                        "按需检测，不影响初始扫描速度".to_string()
                    },
                    t.accent,
                ))
                .child(kpi_card(
                    t,
                    "涉及文件总数",
                    format!("{file_cnt} 个文件"),
                    "均为真实占用空间的独立重复文件".to_string(),
                    gpui::rgb(0x3B82F6),
                ))
                .child(kpi_card(
                    t,
                    "可释放重复空间",
                    format_bytes(wasted_bytes),
                    "每组保留 1 份后其余副本占用的空间".to_string(),
                    gpui::rgb(0x2DD4BF),
                )),
        )
        // 2. Controls bar
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .p(px(2.0))
                                .rounded(px(8.0))
                                .bg(t.bg_input)
                                .border_1()
                                .border_color(t.border)
                                .flex()
                                .gap_1()
                                .children([10u64, 50, 100].into_iter().map(|mb| {
                                    let active = min_mb == mb;
                                    let a = act_thresh.clone();
                                    div()
                                        .id(SharedString::from(format!("dup-mb-{mb}")))
                                        .px_2p5()
                                        .py_1()
                                        .rounded(px(6.0))
                                        .bg(if active { t.bg_card } else { t.bg_input })
                                        .text_xs()
                                        .font_weight(if active {
                                            gpui::FontWeight::SEMIBOLD
                                        } else {
                                            gpui::FontWeight::NORMAL
                                        })
                                        .text_color(if active {
                                            t.text_primary
                                        } else {
                                            t.text_secondary
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            a(DuplicateAction::SetThresholdMB(mb), this, window, cx);
                                        }))
                                        .child(format!(">= {mb} MB"))
                                })),
                        )
                        .child(
                            div()
                                .id("btn-dup-quick")
                                .px_2p5()
                                .py_1()
                                .rounded(px(7.0))
                                .bg(if quick_mode { t.accent_soft } else { t.bg_card })
                                .border_1()
                                .border_color(if quick_mode { t.accent } else { t.border })
                                .text_xs()
                                .text_color(if quick_mode { t.accent } else { t.text_secondary })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    act_quick(DuplicateAction::ToggleQuickMode, this, window, cx);
                                }))
                                .child(if quick_mode {
                                    "极速采样（秒出）"
                                } else {
                                    "全量逐字节校验"
                                }),
                        )
                        .child(
                            div()
                                .id("btn-dup-excl-wt")
                                .px_2p5()
                                .py_1()
                                .rounded(px(7.0))
                                .bg(if exclude_worktrees { t.accent_soft } else { t.bg_card })
                                .border_1()
                                .border_color(if exclude_worktrees { t.accent } else { t.border })
                                .text_xs()
                                .text_color(if exclude_worktrees { t.accent } else { t.text_secondary })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    act_excl_wt(
                                        DuplicateAction::ToggleExcludeWorktrees,
                                        this,
                                        window,
                                        cx,
                                    );
                                }))
                                .child(if exclude_worktrees {
                                    "已忽略 Worktree"
                                } else {
                                    "包含 Worktree"
                                }),
                        )
                        .child(
                            div()
                                .id("btn-dup-scan")
                                .px_3()
                                .py_1()
                                .rounded(px(7.0))
                                .bg(if report.is_none() { t.accent } else { t.bg_card })
                                .border_1()
                                .border_color(if report.is_none() { t.accent } else { t.border })
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(if report.is_none() {
                                    gpui::rgb(0xFFFFFF)
                                } else {
                                    t.text_primary
                                })
                                .cursor_pointer()
                                .when(!scanning, |b| {
                                    b.on_click(cx.listener(move |this, _, window, cx| {
                                        act_scan(DuplicateAction::StartScan, this, window, cx);
                                    }))
                                })
                                .child(if scanning {
                                    "正在比对中..."
                                } else if report.is_some() {
                                    "↻ 重新检测"
                                } else {
                                    "开始查找重复文件"
                                }),
                        )
                        .when(report.is_some() && group_cnt > 0, |row| {
                            row.child(
                                div()
                                    .id("btn-dup-smart")
                                    .px_2p5()
                                    .py_1()
                                    .rounded(px(7.0))
                                    .bg(t.bg_card)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        act_smart(
                                            DuplicateAction::SmartSelectRedundant,
                                            this,
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child("智能勾选多余副本"),
                            )
                            .child(
                                div()
                                    .id("btn-dup-clear")
                                    .px_2p5()
                                    .py_1()
                                    .rounded(px(7.0))
                                    .bg(t.bg_card)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        act_clear(DuplicateAction::ClearSelection, this, window, cx);
                                    }))
                                    .child("清空勾选"),
                            )
                        }),
                )
                .child(
                    div()
                        .id("btn-dup-stage")
                        .px_3p5()
                        .py_1p5()
                        .rounded(px(7.0))
                        .bg(if sel_cnt > 0 { t.accent } else { t.bg_input })
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if sel_cnt > 0 {
                            gpui::rgb(0xFFFFFF)
                        } else {
                            t.text_muted
                        })
                        .cursor_pointer()
                        .when(sel_cnt > 0, |b| {
                            b.hover(|s| s.opacity(0.92)).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    act_stage(
                                        DuplicateAction::StageSelectedToCollector,
                                        this,
                                        window,
                                        cx,
                                    );
                                },
                            ))
                        })
                        .child(if sel_cnt > 0 {
                            format!("加入待清理清单（{sel_cnt} 项 · {}）", format_bytes(sel_bytes))
                        } else {
                            "加入待清理清单（0 项）".to_string()
                        }),
                ),
        )
        // 2.5 Worktree exclusion notice & jump link
        .when(exclude_worktrees && (worktree_count > 0 || excl_wt_files > 0), |col| {
            let notice_text = if excl_wt_files > 0 {
                format!(
                    "已自动忽略 Git Worktree 内的 {excl_wt_files} 个大文件（共 {}），避免直接删文件破坏仓库结构。",
                    format_bytes(excl_wt_bytes)
                )
            } else {
                format!(
                    "默认已忽略 {worktree_count} 个 Git Worktree 目录内的文件，建议前往 Git Worktree 页面由 AI Agent 安全清理。"
                )
            };
            col.child(
                div()
                    .flex_shrink_0()
                    .px_3p5()
                    .py_2p5()
                    .rounded(px(10.0))
                    .bg(gpui::rgba(0x2DD4BF14))
                    .border_1()
                    .border_color(gpui::rgba(0x2DD4BF44))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded(px(3.5))
                                    .bg(gpui::rgb(0x2DD4BF)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(t.text_primary)
                                    .child(notice_text),
                            ),
                    )
                    .child(
                        div()
                            .id("btn-dup-goto-wt")
                            .flex_shrink_0()
                            .px_2p5()
                            .py_1()
                            .rounded(px(6.0))
                            .bg(gpui::rgba(0x2DD4BF22))
                            .border_1()
                            .border_color(gpui::rgba(0x2DD4BF66))
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(gpui::rgb(0x2DD4BF))
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.85))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                act_open_wt(DuplicateAction::OpenWorktreePage, this, window, cx);
                            }))
                            .child("去 Git Worktree 清理 →"),
                    ),
            )
        })
        // 3. Scanning banner or empty state
        .when(scanning, |col| {
            col.child(
                div()
                    .p_8()
                    .rounded(px(12.0))
                    .bg(t.bg_card)
                    .border_1()
                    .border_color(t.accent)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(format!("正在查找 >= {min_mb} MB 的重复文件...")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.text_secondary)
                            .child("正在逐字节核对文件内容，确保完全一致后展示，请稍候..."),
                    ),
            )
        })
        .when(!scanning && report.is_none(), |col| {
            col.child(
                div()
                    .p_8()
                    .rounded(px(12.0))
                    .bg(t.bg_card)
                    .border_1()
                    .border_color(t.border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("快速找出占空间的重复大文件"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.text_muted)
                            .child("选择最小文件大小后点击上方「开始查找重复文件」，帮您精准找出内容完全相同的多余副本。"),
                    ),
            )
        })
        .when(!scanning && report.is_some() && group_cnt == 0, |col| {
            col.child(
                div()
                    .p_8()
                    .rounded(px(12.0))
                    .bg(t.bg_card)
                    .border_1()
                    .border_color(t.border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(format!("未发现 >= {min_mb} MB 的重复文件")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.text_muted)
                            .child("你的存储空间非常干净！也可以调低最小阈值再次检测。"),
                    ),
            )
        })
        // 4. Duplicate Groups list (top 80 groups for silky scroll)
        .when_some(report.filter(|_| !scanning), |col, rep| {
            col.children(rep.groups.iter().take(80).enumerate().map(|(gi, g)| {
                let wasted = g.wasted_bytes();
                let unit_str = format_bytes(g.unit_bytes);
                let a_group = act_rows.clone();

                div()
                    .flex_shrink_0()
                    .w_full()
                    .rounded(px(12.0))
                    .bg(t.bg_card)
                    .border_1()
                    .border_color(t.border)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .border_b_1()
                            .border_color(t.border)
                            .bg(t.bg_panel)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(g.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(1.0))
                                            .rounded(px(999.0))
                                            .bg(gpui::rgba(0x818CF826))
                                            .text_xs()
                                            .text_color(gpui::rgb(0xA5B4FC))
                                            .child(format!("{} 份完全一致", g.copies.len())),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.text_muted)
                                            .child(g.hash_short.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .text_xs()
                                    .child(
                                        div()
                                            .text_color(t.text_secondary)
                                            .child(format!("单份 {unit_str}")),
                                    )
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(gpui::rgb(0x2DD4BF))
                                            .child(format!("可释放 {}", format_bytes(wasted))),
                                    ),
                            ),
                    )
                    .children(g.copies.iter().enumerate().map(|(ci, copy)| {
                        let nid = copy.node_id;
                        let is_checked = selected_nodes.contains(&nid);
                        let open_path = copy.path.clone();
                        let a_chk = a_group.clone();
                        let a_loc = a_group.clone();

                        div()
                            .px_4()
                            .py_2p5()
                            .border_b_1()
                            .border_color(t.border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .text_xs()
                            .hover(|s| s.bg(t.bg_card_hover))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("dup-chk-{gi}-{ci}")))
                                            .w(px(16.0))
                                            .h(px(16.0))
                                            .rounded(px(4.0))
                                            .bg(if is_checked { t.accent } else { t.bg_input })
                                            .border_1()
                                            .border_color(if is_checked {
                                                t.accent
                                            } else {
                                                t.border_strong
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_xs()
                                            .text_color(gpui::rgb(0xFFFFFF))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                a_chk(
                                                    DuplicateAction::ToggleSelectNode(nid),
                                                    this,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(if is_checked { "✓" } else { "" }),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(if copy.suggested_keep {
                                                gpui::rgba(0x3B82F626)
                                            } else {
                                                gpui::rgba(0x2DD4BF22)
                                            })
                                            .text_color(if copy.suggested_keep {
                                                gpui::rgb(0x60A5FA)
                                            } else {
                                                gpui::rgb(0x2DD4BF)
                                            })
                                            .child(if copy.suggested_keep {
                                                "建议保留"
                                            } else {
                                                "多余副本"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_color(t.text_secondary)
                                            .overflow_hidden()
                                            .child(copy.path.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .text_color(t.text_secondary)
                                            .child(unit_str.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_color(t.text_muted)
                                            .child(format_relative_age(copy.modified_ts)),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("dup-loc-{gi}-{ci}")))
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(5.0))
                                            .bg(t.bg_input)
                                            .border_1()
                                            .border_color(t.border)
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.accent_soft).text_color(t.accent))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                a_loc(
                                                    DuplicateAction::LocateInTreemap(nid),
                                                    this,
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child("定位"),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("dup-open-{gi}-{ci}")))
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded(px(5.0))
                                            .bg(t.bg_input)
                                            .border_1()
                                            .border_color(t.border)
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.bg_card_hover).text_color(t.text_primary))
                                            .on_click(move |_, _, _| {
                                                reveal_in_file_manager(&open_path);
                                            })
                                            .child("打开"),
                                    ),
                            )
                    }))
            }))
        })
        )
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
        .p_4()
        .rounded(px(12.0))
        .bg(t.bg_card)
        .border_1()
        .border_color(t.border)
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_xs().text_color(t.text_muted).child(title))
        .child(
            div()
                .text_xl()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(accent)
                .child(value),
        )
        .child(div().text_xs().text_color(t.text_secondary).child(subtitle))
}
