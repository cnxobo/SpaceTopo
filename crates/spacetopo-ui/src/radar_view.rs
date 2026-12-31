use std::f32::consts::TAU;

use gpui::{
    App, Bounds, Hsla, IntoElement, PathBuilder, Pixels, Point, Window, canvas, prelude::*, px,
    rgba,
};

use crate::theme::Theme;

/// Renders a crisp, 60-120fps GPUI vector radar scanning animation inspired by
/// SpaceTopo's Option D palette (Warm Dawn & Clear Sky).
pub fn render_radar_canvas(elapsed_secs: f32, theme: Theme) -> impl IntoElement {
    canvas(
        move |_bounds: Bounds<Pixels>, _window: &mut Window, _cx: &mut App| {},
        move |bounds: Bounds<Pixels>, _state: (), window: &mut Window, _cx: &mut App| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let cx = ox + w * 0.5;
            let cy = oy + h * 0.5;
            let max_r = (w.min(h) * 0.44).max(20.0);

            // 1. Subtle radial concentric rings (4 rings)
            for i in 1..=4 {
                let r = max_r * (i as f32 / 4.0);
                let alpha = if theme.dark {
                    0.18 - (i as f32 * 0.025)
                } else {
                    0.24 - (i as f32 * 0.03)
                };
                let ring_color = color_with_alpha(0x4FA8FF, alpha);
                paint_circle_stroke(window, cx, cy, r, if i == 4 { 1.4 } else { 1.0 }, ring_color);
            }

            // 2. Subtle crosshair axes + 12 outer precision ticks
            let axis_color = color_with_alpha(0x4FA8FF, if theme.dark { 0.11 } else { 0.16 });
            paint_line(window, cx - max_r, cy, cx + max_r, cy, 1.0, axis_color);
            paint_line(window, cx, cy - max_r, cx, cy + max_r, 1.0, axis_color);

            let tick_color = color_with_alpha(0x8CCBFF, if theme.dark { 0.25 } else { 0.35 });
            for k in 0..12 {
                let a = (k as f32 / 12.0) * TAU;
                let r0 = max_r - 4.0;
                let r1 = max_r + 1.0;
                paint_line(
                    window,
                    cx + a.cos() * r0,
                    cy + a.sin() * r0,
                    cx + a.cos() * r1,
                    cy + a.sin() * r1,
                    1.2,
                    tick_color,
                );
            }

            // 3. Rotating radar sweep cone (20 smooth wedge slices trailing 78 degrees)
            let sweep_angle = (elapsed_secs * 1.85) % TAU;
            let trail_rad = 1.36f32; // ~78 deg
            let slices = 20usize;
            let step = trail_rad / slices as f32;

            for s in 0..slices {
                // t = 0 at tail, t = 1 at leading beam
                let t = (s as f32 + 0.5) / slices as f32;
                let a0 = sweep_angle - trail_rad + (s as f32) * step;
                let a1 = a0 + step + 0.008;

                // Smoothly shift hue from mint-aqua at tail to bright sky blue at leading edge
                let hex = if t > 0.55 { 0x4FA8FF } else { 0x4ED4B5 };
                let alpha = (t * t) * if theme.dark { 0.30 } else { 0.24 };
                paint_wedge(window, cx, cy, max_r, a0, a1, color_with_alpha(hex, alpha));
            }

            // Leading crisp radar beam line
            let beam_x = cx + sweep_angle.cos() * max_r;
            let beam_y = cy + sweep_angle.sin() * max_r;
            paint_line(
                window,
                cx,
                cy,
                beam_x,
                beam_y,
                1.8,
                color_with_alpha(0x4FA8FF, 0.92),
            );

            // 4. Detected storage hotspot blips (Option D palette) that illuminate when beam sweeps past
            let blips: &[(f32, f32, f32, u32)] = &[
                (0.68, 0.45, 5.2, 0xFF8F7A), // Coral peach
                (0.46, 1.55, 4.4, 0xFFCA64), // Golden apricot
                (0.80, 2.35, 5.6, 0x4FA8FF), // Sky blue
                (0.55, 3.40, 4.2, 0x4ED4B5), // Mint aqua
                (0.74, 4.50, 4.8, 0xFFB2A6), // Blush coral
                (0.35, 5.35, 3.8, 0x8CCBFF), // Sky ice
                (0.62, 5.85, 4.5, 0x4ED4B5), // Seafoam
            ];

            for &(dist_frac, angle, base_r, hex) in blips {
                // Positive angular distance behind the leading sweep beam
                let mut diff = (sweep_angle - angle).rem_euclid(TAU);
                if diff < 0.0 {
                    diff += TAU;
                }
                // Bright flash right as beam crosses, smooth phosphor decay over ~3.2 rad
                let glow = if diff < 3.4 {
                    let norm = 1.0 - (diff / 3.4);
                    norm * norm
                } else {
                    0.0
                };

                let bx = cx + angle.cos() * (max_r * dist_frac);
                let by = cy + angle.sin() * (max_r * dist_frac);

                // Soft outer halo ring on hit
                if glow > 0.08 {
                    let halo_r = base_r + (1.0 - glow) * 9.0 + 2.0;
                    paint_circle_fill(window, bx, by, halo_r, color_with_alpha(hex, glow * 0.28));
                }
                // Crisp core dot
                let dot_alpha = 0.22 + glow * 0.78;
                paint_circle_fill(
                    window,
                    bx,
                    by,
                    base_r * (0.78 + glow * 0.32),
                    color_with_alpha(hex, dot_alpha),
                );
            }

            // 5. Center radar emitter hub with gentle breathing pulse
            let pulse = 0.5 + 0.5 * (elapsed_secs * 3.8).sin();
            paint_circle_fill(
                window,
                cx,
                cy,
                11.0 + pulse * 3.0,
                color_with_alpha(0x4FA8FF, 0.16 + pulse * 0.10),
            );
            paint_circle_fill(
                window,
                cx,
                cy,
                4.5,
                color_with_alpha(0x4FA8FF, 0.98),
            );
        },
    )
    .size_full()
}

fn color_with_alpha(hex: u32, alpha: f32) -> Hsla {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    rgba((hex << 8) | a).into()
}

fn paint_line(window: &mut Window, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, color: Hsla) {
    let mut pb = PathBuilder::stroke(px(width));
    pb.move_to(Point::new(px(x0), px(y0)));
    pb.line_to(Point::new(px(x1), px(y1)));
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn paint_circle_stroke(window: &mut Window, cx: f32, cy: f32, r: f32, width: f32, color: Hsla) {
    let segs = 56usize;
    let mut pb = PathBuilder::stroke(px(width));
    for i in 0..=segs {
        let a = (i as f32 / segs as f32) * TAU;
        let pt = Point::new(px(cx + a.cos() * r), px(cy + a.sin() * r));
        if i == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn paint_circle_fill(window: &mut Window, cx: f32, cy: f32, r: f32, color: Hsla) {
    let segs = 24usize;
    let mut pb = PathBuilder::fill();
    for i in 0..=segs {
        let a = (i as f32 / segs as f32) * TAU;
        let pt = Point::new(px(cx + a.cos() * r), px(cy + a.sin() * r));
        if i == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

fn paint_wedge(
    window: &mut Window,
    cx: f32,
    cy: f32,
    r: f32,
    a0: f32,
    a1: f32,
    color: Hsla,
) {
    let mut pb = PathBuilder::fill();
    pb.move_to(Point::new(px(cx), px(cy)));
    pb.line_to(Point::new(px(cx + a0.cos() * r), px(cy + a0.sin() * r)));
    let mid = (a0 + a1) * 0.5;
    pb.line_to(Point::new(px(cx + mid.cos() * r), px(cy + mid.sin() * r)));
    pb.line_to(Point::new(px(cx + a1.cos() * r), px(cy + a1.sin() * r)));
    pb.line_to(Point::new(px(cx), px(cy)));
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}
