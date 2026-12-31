use std::collections::HashSet;
use std::rc::Rc;

use gpui::{Context, IntoElement, SharedString, Window, div, prelude::*, px};
use spacetopo_core::{
    AgeBucketStat, DiskTree, ExtensionStat, FileCategory, NodeId, SizeMode, format_bytes,
    format_relative_age,
};
use spacetopo_platform::reveal_in_file_manager;

use crate::theme::Theme;

pub enum LargeFilesAction {
    FocusSearch,
    SetQuickPreset(String),
    ToggleExt(String),        // e.g. "vhdx" (without dot)
    ToggleAge(&'static str),  // e.g. "age:>365d"
    ClearAllFilters,
    ToggleCollector(NodeId),
    LocateInTreemap(NodeId),
}

#[allow(clippy::too_many_arguments)]
pub fn render_large_files_page<V: 'static>(
    tree: &DiskTree,
    size_mode: SizeMode,
    extensions: &[ExtensionStat],
    ages: &[AgeBucketStat],
    matched_count: u64,
    matched_bytes: u64,
    items: &[NodeId],
    filter_text: &str,
    filter_editing: bool,
    active_ext: Option<&str>,
    active_age: Option<&'static str>,
    collector_set: &HashSet<NodeId>,
    theme: Theme,
    on_action: impl Fn(LargeFilesAction, &mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let t = theme;
    let on_action = Rc::new(on_action);

    let quick_presets: &[(&str, &str)] = &[
        ("全部", ""),
        (">100MB", ">100MB"),
        (">1GB", ">1GB"),
        ("镜像/压缩", "ext:zip,7z,rar,iso,vhdx,vhd,tar,gz"),
        ("视频", "ext:mp4,mkv,avi,mov,wmv,webm"),
        ("缓存/日志", "ext:log,tmp,temp,cache,bak,dmp"),
    ];

    let max_ext = extensions.first().map(|e| e.bytes).unwrap_or(1).max(1);
    let max_age = ages.iter().map(|a| a.bytes).max().unwrap_or(1).max(1);
    let age_colors = [
        gpui::rgb(0x38BDF8),
        gpui::rgb(0x0EA5E9),
        gpui::rgb(0x0284C7),
        gpui::rgb(0x4F46E5),
        gpui::rgb(0x64748B),
    ];

    let has_any_filter =
        !filter_text.trim().is_empty() || active_ext.is_some() || active_age.is_some();

    let act_ext = on_action.clone();
    let act_age = on_action.clone();
    let act_search = on_action.clone();
    let act_preset = on_action.clone();
    let act_clear = on_action.clone();
    let act_clear_ext = on_action.clone();
    let act_clear_age = on_action.clone();
    let act_rows = on_action.clone();

    div()
        .size_full()
        .flex()
        .bg(t.bg_app)
        .text_color(t.text_primary)
        // Left Filter Rail: Extensions + File Age
        .child(
            div()
                .id("lf-filter-rail")
                .w(px(280.0))
                .h_full()
                .flex_shrink_0()
                .overflow_y_scroll()
                .border_r_1()
                .border_color(t.border)
                .bg(t.bg_panel)
                .child(
                    div()
                        .w_full()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_4()
                        // Section 1: Extensions
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .mb_1()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(t.text_secondary)
                                                .child("按类型筛选（扩展名 Top）"),
                                        )
                                        .when(active_ext.is_some(), |r| {
                                            r.child(
                                                div()
                                                    .id("lf-clear-ext")
                                                    .text_xs()
                                                    .text_color(t.accent)
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, _, w, cx| {
                                                        act_clear_ext(
                                                            LargeFilesAction::ToggleExt(String::new()),
                                                            this,
                                                            w,
                                                            cx,
                                                        );
                                                    }))
                                                    .child("清除"),
                                            )
                                        }),
                                )
                                .children(extensions.iter().take(18).enumerate().map(|(ei, ext)| {
                                    let frac = (ext.bytes as f32 / max_ext as f32).clamp(0.02, 1.0);
                                    let raw_ext = ext.ext.trim_start_matches('.').to_string();
                                    let selectable = ext.ext.starts_with('.');
                                    let is_active =
                                        selectable && active_ext == Some(raw_ext.as_str());
                                    let cat = FileCategory::from_extension(&raw_ext);
                                    let color = t.category_color(cat);
                                    let a = act_ext.clone();
                                    let raw_for_click = raw_ext.clone();

                                    div()
                                        .id(SharedString::from(format!("lf-ext-{ei}")))
                                        .flex_shrink_0()
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(px(7.0))
                                        .bg(if is_active { t.accent_soft } else { t.bg_panel })
                                        .border_1()
                                        .border_color(if is_active { t.accent } else { t.bg_panel })
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .when(selectable, |el| {
                                            el.cursor_pointer()
                                                .hover(|s| s.bg(t.bg_card_hover))
                                                .on_click(cx.listener(move |this, _, w, cx| {
                                                    a(
                                                        LargeFilesAction::ToggleExt(
                                                            raw_for_click.clone(),
                                                        ),
                                                        this,
                                                        w,
                                                        cx,
                                                    );
                                                }))
                                        })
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
                                                                .flex_shrink_0()
                                                                .rounded(px(2.0))
                                                                .bg(color),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(
                                                                    gpui::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(if is_active {
                                                                    t.accent
                                                                } else {
                                                                    t.text_primary
                                                                })
                                                                .child(ext.ext.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(t.text_muted)
                                                                .child(format_count(ext.file_count)),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_xs()
                                                        .text_color(t.text_secondary)
                                                        .child(format_bytes(ext.bytes)),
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
                                                        .w(gpui::relative(frac))
                                                        .rounded(px(1.5))
                                                        .bg(color),
                                                ),
                                        )
                                })),
                        )
                        // Divider
                        .child(div().flex_shrink_0().h(px(1.0)).w_full().bg(t.border))
                        // Section 2: File Age
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .mb_1()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(t.text_secondary)
                                                .child("按时间筛选（文件年龄）"),
                                        )
                                        .when(active_age.is_some(), |r| {
                                            r.child(
                                                div()
                                                    .id("lf-clear-age")
                                                    .text_xs()
                                                    .text_color(t.accent)
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, _, w, cx| {
                                                        act_clear_age(
                                                            LargeFilesAction::ToggleAge(""),
                                                            this,
                                                            w,
                                                            cx,
                                                        );
                                                    }))
                                                    .child("清除"),
                                            )
                                        }),
                                )
                                .children(ages.iter().enumerate().map(|(ai, age)| {
                                    let frac = (age.bytes as f32 / max_age as f32).clamp(0.02, 1.0);
                                    let color = age_colors[ai.min(age_colors.len() - 1)];
                                    let selectable = !age.query.is_empty();
                                    let is_active = selectable && active_age == Some(age.query);
                                    let a = act_age.clone();
                                    let q = age.query;

                                    div()
                                        .id(SharedString::from(format!("lf-age-{ai}")))
                                        .flex_shrink_0()
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(px(7.0))
                                        .bg(if is_active { t.accent_soft } else { t.bg_panel })
                                        .border_1()
                                        .border_color(if is_active { t.accent } else { t.bg_panel })
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .when(selectable, |el| {
                                            el.cursor_pointer()
                                                .hover(|s| s.bg(t.bg_card_hover))
                                                .on_click(cx.listener(move |this, _, w, cx| {
                                                    a(LargeFilesAction::ToggleAge(q), this, w, cx);
                                                }))
                                        })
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
                                                                .font_weight(
                                                                    gpui::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(if is_active {
                                                                    t.accent
                                                                } else {
                                                                    t.text_primary
                                                                })
                                                                .child(age.label),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(t.text_secondary)
                                                        .child(format_bytes(age.bytes)),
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
                                                        .w(gpui::relative(frac))
                                                        .rounded(px(1.5))
                                                        .bg(color),
                                                ),
                                        )
                                })),
                        ),
                ),
        )
        // Right Main Wide File Table
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                // Top Search + Quick Filter Chips + Hit Count
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .id("lf-search-box")
                                        .w(px(250.0))
                                        .h(px(30.0))
                                        .px_2p5()
                                        .rounded(px(7.0))
                                        .bg(t.bg_input)
                                        .border_1()
                                        .border_color(if filter_editing {
                                            t.accent
                                        } else {
                                            t.border_strong
                                        })
                                        .flex()
                                        .items_center()
                                        .text_xs()
                                        .cursor_text()
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            act_search(LargeFilesAction::FocusSearch, this, w, cx);
                                        }))
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .text_color(if filter_text.is_empty() {
                                                    t.text_muted
                                                } else {
                                                    t.text_primary
                                                })
                                                .child(if filter_text.is_empty() {
                                                    if filter_editing {
                                                        "搜索文件名，或输入 >1GB / *.mp4|".to_string()
                                                    } else {
                                                        "搜索文件名，或输入 >1GB / *.mp4".to_string()
                                                    }
                                                } else if filter_editing {
                                                    format!("{filter_text}|")
                                                } else {
                                                    filter_text.to_string()
                                                }),
                                        ),
                                )
                                .children(quick_presets.iter().enumerate().map(
                                    |(pi, &(label, query))| {
                                        let is_active = if query.is_empty() {
                                            !has_any_filter
                                        } else {
                                            filter_text.trim().eq_ignore_ascii_case(query)
                                        };
                                        let a = act_preset.clone();
                                        let q = query.to_string();
                                        div()
                                            .id(SharedString::from(format!("lf-preset-{pi}")))
                                            .px_2p5()
                                            .py_1()
                                            .rounded(px(999.0))
                                            .bg(if is_active { t.accent_soft } else { t.bg_card })
                                            .border_1()
                                            .border_color(if is_active { t.accent } else { t.border })
                                            .text_xs()
                                            .text_color(if is_active {
                                                t.accent
                                            } else {
                                                t.text_secondary
                                            })
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.bg_card_hover))
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                if q.is_empty() {
                                                    a(LargeFilesAction::ClearAllFilters, this, w, cx);
                                                } else {
                                                    a(
                                                        LargeFilesAction::SetQuickPreset(q.clone()),
                                                        this,
                                                        w,
                                                        cx,
                                                    );
                                                }
                                            }))
                                            .child(label)
                                    },
                                )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.text_secondary)
                                .child(format!(
                                    "命中 {} 个文件 · 合计 {}（展示前 {} 项）",
                                    format_count(matched_count),
                                    format_bytes(matched_bytes),
                                    items.len()
                                )),
                        ),
                )
                // Active Filter Banner
                .when(has_any_filter, |col| {
                    let mut parts = Vec::new();
                    if let Some(ext) = active_ext {
                        parts.push(format!("类型 .{ext}"));
                    }
                    if let Some(age_q) = active_age {
                        let age_lbl = ages
                            .iter()
                            .find(|a| a.query == age_q)
                            .map(|a| a.label)
                            .unwrap_or(age_q);
                        parts.push(format!("时间 {age_lbl}"));
                    }
                    if !filter_text.trim().is_empty() {
                        parts.push(format!("筛选 \"{}\"", filter_text.trim()));
                    }
                    col.child(
                        div()
                            .flex_shrink_0()
                            .px_3()
                            .py_1p5()
                            .rounded(px(8.0))
                            .bg(t.accent_soft)
                            .border_1()
                            .border_color(t.accent)
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(
                                div()
                                    .text_color(t.text_primary)
                                    .child(format!("当前筛选：{}", parts.join("  ·  "))),
                            )
                            .child(
                                div()
                                    .id("lf-reset-all")
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t.accent)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        act_clear(LargeFilesAction::ClearAllFilters, this, w, cx);
                                    }))
                                    .child("重置筛选 ✕"),
                            ),
                    )
                })
                // Wide File List Card
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.bg_panel)
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        // Table Header
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_3p5()
                                .py_2()
                                .border_b_1()
                                .border_color(t.border)
                                .bg(t.bg_card)
                                .flex()
                                .items_center()
                                .gap_3()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(t.text_muted)
                                .child(div().w(px(20.0)).child(""))
                                .child(div().flex_1().min_w_0().child("文件名与路径"))
                                .child(div().w(px(84.0)).child("修改时间"))
                                .child(div().w(px(90.0)).child("占用空间"))
                                .child(div().w(px(104.0)).child("操作")),
                        )
                        // Scrollable Rows
                        .child(
                            div()
                                .id("lf-rows-scroll")
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_y_scroll()
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .when(items.is_empty(), |list| {
                                            list.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .p_8()
                                                    .flex()
                                                    .justify_center()
                                                    .text_sm()
                                                    .text_color(t.text_muted)
                                                    .child("当前筛选条件下没有匹配的大文件"),
                                            )
                                        })
                                        .children(items.iter().enumerate().map(|(ri, &fid)| {
                                            let n = tree.node(fid);
                                            let name = tree.node_name(fid).to_string();
                                            let full_path = tree.full_path(fid);
                                            let open_path = full_path.clone();
                                            let sz = n.size(size_mode);
                                            let age_str = format_relative_age(n.modified_ts);
                                            let color = t.category_color(n.category);
                                            let checked = collector_set.contains(&fid);
                                            let a_chk = act_rows.clone();
                                            let a_loc = act_rows.clone();

                                            div()
                                                .id(SharedString::from(format!("lf-row-{ri}")))
                                                .flex_shrink_0()
                                                .px_3p5()
                                                .py_2()
                                                .border_b_1()
                                                .border_color(t.border)
                                                .bg(if checked { t.accent_soft } else { t.bg_panel })
                                                .flex()
                                                .items_center()
                                                .gap_3()
                                                .hover(|s| s.bg(t.bg_card_hover))
                                                // Checkbox -> direct toggle in 待清理清单
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!("lf-chk-{ri}")))
                                                        .w(px(16.0))
                                                        .h(px(16.0))
                                                        .flex_shrink_0()
                                                        .rounded(px(4.0))
                                                        .bg(if checked { t.accent } else { t.bg_input })
                                                        .border_1()
                                                        .border_color(if checked {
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
                                                        .on_click(cx.listener(
                                                            move |this, _, w, cx| {
                                                                a_chk(
                                                                    LargeFilesAction::ToggleCollector(
                                                                        fid,
                                                                    ),
                                                                    this,
                                                                    w,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(if checked { "✓" } else { "" }),
                                                )
                                                // Name + Full Path
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(2.0))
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
                                                                        .flex_shrink_0()
                                                                        .rounded(px(2.0))
                                                                        .bg(color),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .font_weight(
                                                                            gpui::FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(t.text_primary)
                                                                        .overflow_hidden()
                                                                        .child(name),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(t.text_muted)
                                                                .overflow_hidden()
                                                                .child(full_path),
                                                        ),
                                                )
                                                // Modified age
                                                .child(
                                                    div()
                                                        .w(px(84.0))
                                                        .flex_shrink_0()
                                                        .text_xs()
                                                        .text_color(t.text_secondary)
                                                        .child(age_str),
                                                )
                                                // Size
                                                .child(
                                                    div()
                                                        .w(px(90.0))
                                                        .flex_shrink_0()
                                                        .text_xs()
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .text_color(t.text_primary)
                                                        .child(format_bytes(sz)),
                                                )
                                                // Actions: 定位 / 打开
                                                .child(
                                                    div()
                                                        .w(px(104.0))
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "lf-loc-{ri}"
                                                                )))
                                                                .px_2()
                                                                .py(px(3.0))
                                                                .rounded(px(5.0))
                                                                .bg(t.bg_card)
                                                                .border_1()
                                                                .border_color(t.border)
                                                                .text_xs()
                                                                .text_color(t.text_secondary)
                                                                .cursor_pointer()
                                                                .hover(|s| {
                                                                    s.bg(t.bg_card_hover)
                                                                        .text_color(t.text_primary)
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, w, cx| {
                                                                        a_loc(
                                                                            LargeFilesAction::LocateInTreemap(fid),
                                                                            this,
                                                                            w,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .child("定位"),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "lf-open-{ri}"
                                                                )))
                                                                .px_2()
                                                                .py(px(3.0))
                                                                .rounded(px(5.0))
                                                                .bg(t.bg_card)
                                                                .border_1()
                                                                .border_color(t.border)
                                                                .text_xs()
                                                                .text_color(t.text_secondary)
                                                                .cursor_pointer()
                                                                .hover(|s| {
                                                                    s.bg(t.bg_card_hover)
                                                                        .text_color(t.text_primary)
                                                                })
                                                                .on_click(move |_, _, _| {
                                                                    reveal_in_file_manager(&open_path);
                                                                })
                                                                .child("打开"),
                                                        ),
                                                )
                                        })),
                                ),
                        ),
                ),
        )
}

fn format_count(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}
