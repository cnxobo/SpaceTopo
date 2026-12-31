use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Bounds, Context, Corners, Edges, FontWeight, Hsla, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, TextRun,
    Window, canvas, div, fill, prelude::*, px, size,
};
use spacetopo_core::{
    DiskTree, FilterQuery, NestedTreemapConfig, NodeId, Rect, SizeMode, TreemapItem,
    compute_nested_treemap, format_bytes,
};

use crate::theme::{ColorMode, Theme};

#[derive(Default)]
pub struct TreemapLayoutCache {
    pub origin_x: f32,
    pub origin_y: f32,
    pub width: f32,
    pub height: f32,
    pub items: Vec<TreemapItem>,
}

impl TreemapLayoutCache {
    pub fn hit_test(&self, window_pos: Point<Pixels>) -> Option<TreemapItem> {
        let px_x = f32::from(window_pos.x) - self.origin_x;
        let px_y = f32::from(window_pos.y) - self.origin_y;
        if px_x < 0.0 || px_y < 0.0 || px_x > self.width || px_y > self.height {
            return None;
        }
        for item in self.items.iter().rev() {
            if item.rect.contains(px_x, px_y) {
                return Some(*item);
            }
        }
        None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_treemap_canvas<V: 'static>(
    tree: Arc<DiskTree>,
    current_root: NodeId,
    size_mode: SizeMode,
    color_mode: ColorMode,
    max_depth: u8,
    filter: FilterQuery,
    hovered: Option<NodeId>,
    selected: Option<NodeId>,
    collector_set: HashSet<NodeId>,
    theme: Theme,
    cache: Rc<RefCell<TreemapLayoutCache>>,
    on_hover: impl Fn(Option<NodeId>, &mut V, &mut Window, &mut Context<V>) + 'static,
    on_click: impl Fn(TreemapItem, usize, MouseButton, Point<Pixels>, &mut V, &mut Window, &mut Context<V>)
        + 'static,
    on_wheel_depth: impl Fn(i8, &mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let cache_prepaint = cache.clone();
    let cache_move = cache.clone();
    let cache_click = cache.clone();
    let on_click = Rc::new(on_click);
    let on_click_left = on_click.clone();
    let tree_prepaint = tree.clone();
    let tree_paint = tree;
    let filter_active = !filter.is_empty();
    let root_total = tree_paint.node(current_root).size(size_mode).max(1) as f32;

    let cv = canvas(
        move |bounds: Bounds<Pixels>, _window: &mut Window, _cx: &mut App| {
            let w = f32::from(bounds.size.width).max(0.0);
            let h = f32::from(bounds.size.height).max(0.0);
            let cfg = NestedTreemapConfig {
                max_depth,
                ..Default::default()
            };
            let items = compute_nested_treemap(
                &tree_prepaint,
                current_root,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w,
                    h,
                },
                size_mode,
                if filter.is_empty() {
                    None
                } else {
                    Some(&filter)
                },
                cfg,
            );
            {
                let mut c = cache_prepaint.borrow_mut();
                c.origin_x = f32::from(bounds.origin.x);
                c.origin_y = f32::from(bounds.origin.y);
                c.width = w;
                c.height = h;
                c.items = items.clone();
            }
            items
        },
        move |bounds: Bounds<Pixels>,
              items: Vec<TreemapItem>,
              window: &mut Window,
              cx: &mut App| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);

            window.paint_quad(fill(bounds, theme.treemap_canvas_bg));

            let font = window.text_style().font();
            let text_primary: Hsla = theme.text_primary.into();
            let text_secondary: Hsla = theme.text_secondary.into();
            let text_muted: Hsla = theme.text_muted.into();
            let text_light: Hsla = gpui::rgb(0xFFFFFF).into();
            let text_light_soft: Hsla = gpui::rgba(0xE0F2FEE0).into();

            for item in &items {
                let gap = if item.depth == 0 { 2.5 } else { 1.5 };
                let rw = (item.rect.w - gap).max(1.0);
                let rh = (item.rect.h - gap).max(1.0);
                let rx = ox + item.rect.x + gap * 0.5;
                let ry = oy + item.rect.y + gap * 0.5;

                let rect_bounds = Bounds {
                    origin: Point::new(px(rx), px(ry)),
                    size: size(px(rw), px(rh)),
                };

                // Aggregated tiny-files tile
                if item.aggregate_count > 0 {
                    let (mut bg, mut border) = theme.dir_cool_colors(item.depth + 1);
                    bg.a = 0.45;
                    border.a = 0.45;
                    window.paint_quad(gpui::PaintQuad {
                        bounds: rect_bounds,
                        corner_radii: Corners::all(px(4.0)),
                        background: bg.into(),
                        border_widths: Edges::all(px(1.0)),
                        border_color: border,
                        border_style: gpui::BorderStyle::Dashed,
                    });

                    if rw >= 64.0 && rh >= 22.0 {
                        let label: SharedString = format!(
                            "其余 {} 项 · {}",
                            item.aggregate_count,
                            format_bytes(item.aggregate_bytes)
                        )
                        .into();
                        let run = TextRun {
                            len: label.len(),
                            font: font.clone(),
                            color: text_muted,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped = window
                            .text_system()
                            .shape_line(label, px(10.5), &[run], None);
                        let clip = Bounds {
                            origin: Point::new(px(rx + 4.0), px(ry + 2.0)),
                            size: size(px((rw - 8.0).max(4.0)), px((rh - 4.0).max(4.0))),
                        };
                        window.with_content_mask(
                            Some(gpui::ContentMask { bounds: clip }),
                            |window| {
                                let _ = shaped.paint(
                                    Point::new(px(rx + 6.0), px(ry + 4.0)),
                                    px(14.0),
                                    gpui::TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            },
                        );
                    }
                    continue;
                }

                let node = tree_paint.node(item.node_id);
                let node_sz = node.size(size_mode);
                let share = (node_sz as f32 / root_total).clamp(0.0, 1.0);
                let is_hovered = hovered == Some(item.node_id);
                let is_selected = selected == Some(item.node_id);
                let in_collector = collector_set.contains(&item.node_id);

                let (mut bg, base_border): (Hsla, Hsla) = match color_mode {
                    ColorMode::SemanticCool => {
                        if item.is_dir {
                            theme.dir_cool_colors(item.depth)
                        } else {
                            let fill_c: Hsla = theme.category_color(node.category).into();
                            let border_c: Hsla = if theme.dark {
                                gpui::rgba(0x00000055).into()
                            } else {
                                gpui::rgba(0xFFFFFF88).into()
                            };
                            (fill_c, border_c)
                        }
                    }
                    ColorMode::SizeHeatCool => theme.cool_heat_colors(share, item.is_dir),
                };

                if filter_active && !item.is_dir && !item.filter_match {
                    bg.a = 0.22;
                }

                let (border_color, border_w) = if is_hovered {
                    (theme.treemap_hover_border, 2.0)
                } else if is_selected {
                    (theme.treemap_select_border, 2.2)
                } else if in_collector {
                    (theme.treemap_collector_border, 1.8)
                } else {
                    (base_border, if item.is_dir { 1.0 } else { 0.75 })
                };

                let radius = if item.depth == 0 { 6.0 } else { 4.0 };
                window.paint_quad(gpui::PaintQuad {
                    bounds: rect_bounds,
                    corner_radii: Corners::all(px(radius)),
                    background: bg.into(),
                    border_widths: Edges::all(px(border_w)),
                    border_color,
                    border_style: gpui::BorderStyle::Solid,
                });

                // Render label with guaranteed right-aligned size visibility (never clipped by long names!)
                let label_min_w = 50.0;
                let label_min_h = 18.0;

                if rw >= label_min_w && rh >= label_min_h {
                    let name: SharedString = tree_paint.node_name(item.node_id).to_string().into();
                    let sz_str: SharedString = format_bytes(node_sz).into();

                    let mut name_color = if item.is_dir { text_primary } else { text_light };
                    let mut size_color = if item.is_dir {
                        text_secondary
                    } else {
                        text_light_soft
                    };
                    if filter_active && !item.is_dir && !item.filter_match {
                        name_color.a = 0.35;
                        size_color.a = 0.35;
                    }

                    let mut name_font = font.clone();
                    if item.has_header {
                        name_font.weight = FontWeight::MEDIUM;
                    }

                    let sz_run = TextRun {
                        len: sz_str.len(),
                        font: font.clone(),
                        color: size_color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped_sz =
                        window
                            .text_system()
                            .shape_line(sz_str, px(10.5), &[sz_run], None);
                    let sz_w = f32::from(shaped_sz.width());

                    let name_run = TextRun {
                        len: name.len(),
                        font: name_font,
                        color: name_color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped_name =
                        window
                            .text_system()
                            .shape_line(name, px(11.0), &[name_run], None);

                    // Wide enough for single-line [Name ...  Size] with size pinned to right edge
                    if rw >= sz_w + 56.0 {
                        let pad_x = 6.0;
                        let name_max_w = (rw - sz_w - pad_x * 2.0 - 8.0).max(12.0);
                        let line_h = if item.has_header { 18.0 } else { (rh - 4.0).min(18.0) };

                        let name_clip = Bounds {
                            origin: Point::new(px(rx + pad_x), px(ry + 2.0)),
                            size: size(px(name_max_w), px(line_h)),
                        };
                        window.with_content_mask(
                            Some(gpui::ContentMask { bounds: name_clip }),
                            |window| {
                                let _ = shaped_name.paint(
                                    Point::new(px(rx + pad_x), px(ry + 3.0)),
                                    px(15.0),
                                    gpui::TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            },
                        );

                        // Right-pinned size label (always visible regardless of filename length!)
                        let sz_x = rx + rw - pad_x - sz_w;
                        let sz_clip = Bounds {
                            origin: Point::new(px(sz_x - 2.0), px(ry + 2.0)),
                            size: size(px(sz_w + 4.0), px(line_h)),
                        };
                        window.with_content_mask(
                            Some(gpui::ContentMask { bounds: sz_clip }),
                            |window| {
                                let _ = shaped_sz.paint(
                                    Point::new(px(sz_x), px(ry + 3.0)),
                                    px(15.0),
                                    gpui::TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            },
                        );
                    } else {
                        // Narrow block: line 1 = name, line 2 = size (if height allows)
                        let pad_x = 5.0;
                        let max_w = (rw - pad_x * 2.0).max(8.0);
                        let clip1 = Bounds {
                            origin: Point::new(px(rx + pad_x), px(ry + 2.0)),
                            size: size(px(max_w), px(16.0)),
                        };
                        window.with_content_mask(
                            Some(gpui::ContentMask { bounds: clip1 }),
                            |window| {
                                let _ = shaped_name.paint(
                                    Point::new(px(rx + pad_x), px(ry + 3.0)),
                                    px(14.0),
                                    gpui::TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            },
                        );

                        if !item.has_header && rh >= 34.0 {
                            let clip2 = Bounds {
                                origin: Point::new(px(rx + pad_x), px(ry + 17.0)),
                                size: size(px(max_w), px(15.0)),
                            };
                            window.with_content_mask(
                                Some(gpui::ContentMask { bounds: clip2 }),
                                |window| {
                                    let _ = shaped_sz.paint(
                                        Point::new(px(rx + pad_x), px(ry + 18.0)),
                                        px(14.0),
                                        gpui::TextAlign::Left,
                                        None,
                                        window,
                                        cx,
                                    );
                                },
                            );
                        }
                    }
                }
            }
        },
    )
    .size_full();

    div()
        .size_full()
        .relative()
        .cursor_pointer()
        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, window, cx| {
            let hit = cache_move
                .borrow()
                .hit_test(ev.position)
                .map(|it| it.node_id);
            on_hover(hit, this, window, cx);
        }))
        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, cx| {
            let dy = match ev.delta {
                ScrollDelta::Lines(pt) => pt.y,
                ScrollDelta::Pixels(pt) => f32::from(pt.y),
            };
            if dy > 0.0 {
                on_wheel_depth(1, this, window, cx);
            } else if dy < 0.0 {
                on_wheel_depth(-1, this, window, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                if let Some(hit) = cache_click.borrow().hit_test(ev.position) {
                    on_click_left(
                        hit,
                        ev.click_count,
                        MouseButton::Left,
                        ev.position,
                        this,
                        window,
                        cx,
                    );
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                if let Some(hit) = cache.borrow().hit_test(ev.position) {
                    on_click(
                        hit,
                        ev.click_count,
                        MouseButton::Right,
                        ev.position,
                        this,
                        window,
                        cx,
                    );
                }
            }),
        )
        .child(cv)
}
