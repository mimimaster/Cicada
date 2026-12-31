use cpui::{
    Color, ColorStop, FillRule, Font, GradientShape, LineCap, Path, Rect, Sizing, StrokeStyle, Ui,
};

use crate::contracts::{format_bucket_label, BucketGranularity, TimelineData};
use crate::ui::theme::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrafficChartStyle {
    #[default]
    Area,
    Bar,
}

#[derive(Debug, Default)]
pub struct TrafficChartState {
    pub last_rect: Rect,
    pub hovered_index: Option<usize>,
}

const PAD_X: f32 = 4.0;
const PAD_TOP: f32 = 8.0;
const PAD_BOTTOM: f32 = 20.0;
const GRID_DASH: [f32; 2] = [3.0, 4.0];
const GRID_FRACS: [f32; 3] = [0.25, 0.50, 0.75];

/// Resolves and stores pointer hover bucket index against `state.last_rect`.
/// Call before rendering external header telemetry so the readout and crosshair stay same-frame synced.
pub fn update_traffic_chart_hover(
    ui: &Ui<'_>,
    state: &mut TrafficChartState,
    data: &TimelineData,
    chart_style: TrafficChartStyle,
) {
    let points = &data.points;
    let mut next_hover: Option<usize> = None;
    if !points.is_empty() && state.last_rect.w > PAD_X * 2.0 {
        if let Some((px, py)) = ui.pointer() {
            let r = state.last_rect;
            if px >= r.x && px <= r.x + r.w && py >= r.y && py <= r.y + r.h {
                let inner_w = (r.w - PAD_X * 2.0).max(1.0);
                let idx = if chart_style == TrafficChartStyle::Area && points.len() > 1 {
                    let frac = ((px - r.x - PAD_X) / inner_w).clamp(0.0, 1.0);
                    (frac * (points.len() - 1) as f32).round() as usize
                } else {
                    let rel_x = (px - r.x - PAD_X).clamp(0.0, inner_w - 0.01);
                    ((rel_x / inner_w) * points.len() as f32) as usize
                };
                if idx < points.len() {
                    next_hover = Some(idx);
                }
            }
        }
    }
    state.hovered_index = next_hover;
}

/// Frameless interactive dual-series trend chart (`Area` smooth gradient or `Bar` stacked).
/// Call [`update_traffic_chart_hover`] beforehand if external header telemetry reads `state.hovered_index`.
pub fn traffic_chart(
    ui: &mut Ui<'_>,
    state: &mut TrafficChartState,
    data: &TimelineData,
    selected_bucket: Option<i64>,
    chart_style: TrafficChartStyle,
    height: f32,
    p: Palette,
) -> Option<Option<i64>> {
    let points = &data.points;
    let gran = data.granularity.unwrap_or(BucketGranularity::Hour);
    let max_total = points
        .iter()
        .map(|pt| pt.up_bytes.saturating_add(pt.down_bytes))
        .max()
        .unwrap_or(0)
        .max(1);

    let next_hover = state.hovered_index;

    let resp = ui
        .canvas(Sizing::FILL, height)
        .track_pointer()
        .paint(|painter| {
            let (w, h) = painter.size();
            if w <= PAD_X * 2.0 + 4.0 || h <= PAD_TOP + PAD_BOTTOM + 4.0 {
                return;
            }

            let inner_w = (w - PAD_X * 2.0).max(1.0);
            let inner_h = (h - PAD_TOP - PAD_BOTTOM).max(1.0);
            let baseline_y = PAD_TOP + inner_h;

            // Subtle dashed horizontal guides + solid baseline (no outer box)
            let grid_style = StrokeStyle::new(1.0).dash(&GRID_DASH, 0.0);
            for frac in GRID_FRACS {
                let gy = PAD_TOP + inner_h * (1.0 - frac);
                let mut gpath = Path::new();
                gpath.move_to(PAD_X, gy).line_to(PAD_X + inner_w, gy);
                painter.stroke_path(&gpath, grid_style, p.hairline);
            }
            painter.line(
                (PAD_X, baseline_y),
                (PAD_X + inner_w, baseline_y),
                1.0,
                p.hairline_strong,
            );

            if points.is_empty() {
                return;
            }

            let n = points.len();
            let has_data = points
                .iter()
                .any(|pt| pt.up_bytes > 0 || pt.down_bytes > 0);
            let selected_idx =
                selected_bucket.and_then(|b| points.iter().position(|pt| pt.key == b));

            match chart_style {
                TrafficChartStyle::Area => {
                    let xs: Vec<f32> = if n == 1 {
                        vec![PAD_X + inner_w * 0.5]
                    } else {
                        (0..n)
                            .map(|i| PAD_X + (i as f32 / (n - 1) as f32) * inner_w)
                            .collect()
                    };
                    let ys_total: Vec<f32> = points
                        .iter()
                        .map(|pt| {
                            let total = pt.up_bytes.saturating_add(pt.down_bytes);
                            let frac = (total as f64 / max_total as f64) as f32;
                            (baseline_y - frac * inner_h).clamp(PAD_TOP, baseline_y)
                        })
                        .collect();
                    let ys_down: Vec<f32> = points
                        .iter()
                        .map(|pt| {
                            let frac = (pt.down_bytes as f64 / max_total as f64) as f32;
                            (baseline_y - frac * inner_h).clamp(PAD_TOP, baseline_y)
                        })
                        .collect();

                    if let Some(s_idx) = selected_idx {
                        let slot_w = (inner_w / n.max(1) as f32).clamp(12.0, 36.0);
                        let left = (xs[s_idx] - slot_w * 0.5).max(PAD_X);
                        let right = (xs[s_idx] + slot_w * 0.5).min(PAD_X + inner_w);
                        if right > left {
                            painter.rounded(
                                Rect::new(left, PAD_TOP, right - left, inner_h),
                                4.0,
                                p.accent_wash,
                            );
                        }
                    }

                    if n == 1 && has_data {
                        let x0 = xs[0];
                        let pt0 = &points[0];
                        painter.line(
                            (x0, ys_total[0]),
                            (x0, baseline_y),
                            2.0,
                            if pt0.up_bytes > 0 {
                                p.up.alpha(0.55)
                            } else {
                                p.down.alpha(0.55)
                            },
                        );
                        if pt0.up_bytes > 0 {
                            draw_dot(painter, x0, ys_total[0], p.up, p.s2);
                        }
                        if pt0.down_bytes > 0 {
                            draw_dot(painter, x0, ys_down[0], p.down, p.s2);
                        }
                    } else if n >= 2 && has_data {
                        let area_bounds = Rect::new(PAD_X, PAD_TOP, inner_w, inner_h);
                        let curve_alpha = if selected_bucket.is_some() { 0.85 } else { 0.95 };

                        if points.iter().any(|pt| pt.up_bytes > 0) {
                            let (line_total, area_total) =
                                build_monotone_area_paths(&xs, &ys_total, PAD_TOP, baseline_y);
                            let stops_up = [
                                ColorStop::new(p.up.alpha(0.24), 0.0),
                                ColorStop::new(p.up.alpha(0.02), 1.0),
                            ];
                            painter.fill_path_gradient(
                                &area_total,
                                FillRule::NonZero,
                                GradientShape::Linear(180.0),
                                &stops_up,
                                area_bounds,
                            );
                            painter.stroke_path(
                                &line_total,
                                StrokeStyle::new(1.8).cap(LineCap::Round),
                                p.up.alpha(curve_alpha),
                            );
                        }

                        if points.iter().any(|pt| pt.down_bytes > 0) {
                            let (line_down, area_down) =
                                build_monotone_area_paths(&xs, &ys_down, PAD_TOP, baseline_y);
                            let stops_down = [
                                ColorStop::new(p.down.alpha(0.28), 0.0),
                                ColorStop::new(p.down.alpha(0.02), 1.0),
                            ];
                            painter.fill_path_gradient(
                                &area_down,
                                FillRule::NonZero,
                                GradientShape::Linear(180.0),
                                &stops_down,
                                area_bounds,
                            );
                            painter.stroke_path(
                                &line_down,
                                StrokeStyle::new(1.8).cap(LineCap::Round),
                                p.down.alpha(curve_alpha),
                            );
                        }
                    }

                    // Active crosshair & crisp dots for hovered or locked bucket
                    let focus_idx = next_hover.or(selected_idx);
                    if let Some(fi) = focus_idx {
                        let fx = xs[fi];
                        painter.line(
                            (fx, PAD_TOP),
                            (fx, baseline_y),
                            1.0,
                            if selected_idx == Some(fi) {
                                p.accent.alpha(0.65)
                            } else {
                                p.hairline_strong
                            },
                        );
                        let pt = &points[fi];
                        if pt.up_bytes > 0 {
                            draw_dot(painter, fx, ys_total[fi], p.up, p.s2);
                        }
                        if pt.down_bytes > 0 {
                            draw_dot(painter, fx, ys_down[fi], p.down, p.s2);
                        }
                    }
                }
                TrafficChartStyle::Bar => {
                    let slot_w = inner_w / n as f32;
                    let bar_gap = (slot_w * 0.24).clamp(1.0, 5.0);
                    let bar_w = (slot_w - bar_gap).max(2.0);
                    let radius = (bar_w * 0.35).min(3.5);

                    for (i, pt) in points.iter().enumerate() {
                        let x = PAD_X + i as f32 * slot_w + bar_gap * 0.5;
                        let is_hovered = next_hover == Some(i);
                        let is_selected = selected_bucket == Some(pt.key);

                        if is_hovered || is_selected {
                            let bg = if is_selected {
                                p.accent_wash
                            } else {
                                p.hover_wash
                            };
                            painter.rounded(
                                Rect::new(
                                    PAD_X + i as f32 * slot_w,
                                    PAD_TOP - 2.0,
                                    slot_w,
                                    inner_h + 2.0,
                                ),
                                4.0,
                                bg,
                            );
                        }

                        let total = pt.up_bytes.saturating_add(pt.down_bytes);
                        if total == 0 {
                            continue;
                        }
                        let down_h =
                            ((pt.down_bytes as f64 / max_total as f64) * inner_h as f64) as f32;
                        let up_h =
                            ((pt.up_bytes as f64 / max_total as f64) * inner_h as f64) as f32;
                        let down_draw_h = if pt.down_bytes > 0 {
                            down_h.max(2.0)
                        } else {
                            0.0
                        };
                        let up_draw_h = if pt.up_bytes > 0 { up_h.max(2.0) } else { 0.0 };

                        let alpha = if selected_bucket.is_some() && !is_selected && !is_hovered {
                            0.28
                        } else {
                            0.92
                        };

                        if down_draw_h > 0.0 {
                            let y = (baseline_y - down_draw_h).max(PAD_TOP);
                            let down_corners = if up_draw_h > 0.0 {
                                [0.0, 0.0, 0.0, 0.0]
                            } else {
                                [radius, radius, 0.0, 0.0]
                            };
                            painter.rounded(
                                Rect::new(x, y, bar_w, baseline_y - y),
                                down_corners,
                                p.down.alpha(alpha),
                            );
                        }
                        if up_draw_h > 0.0 {
                            let seam = if down_draw_h > 0.0 { 1.0 } else { 0.0 };
                            let bottom = (baseline_y - down_draw_h - seam).max(PAD_TOP);
                            let stack_top = (bottom - up_draw_h).max(PAD_TOP);
                            let seg_h = (bottom - stack_top).max(1.5);
                            painter.rounded(
                                Rect::new(x, stack_top, bar_w, seg_h),
                                [radius, radius, 0.0, 0.0],
                                p.up.alpha(alpha),
                            );
                        }
                    }
                }
            }

            // Bottom X-axis time ticks
            let label_font = Font::ui(10.0);
            let mut indices = [0usize; 5];
            let idx_count = if n >= 5 {
                indices = [0, n / 4, n / 2, (n * 3) / 4, n - 1];
                5
            } else if n >= 3 {
                indices[0] = 0;
                indices[1] = n / 2;
                indices[2] = n - 1;
                3
            } else {
                for (slot, dst) in indices.iter_mut().take(n).enumerate() {
                    *dst = slot;
                }
                n
            };
            let slot_w = inner_w / n.max(1) as f32;
            for &idx in &indices[..idx_count] {
                if let Some(pt) = points.get(idx) {
                    let text = format_bucket_label(pt.key, gran);
                    let tw = painter.measure(label_font, &text);
                    let center = if chart_style == TrafficChartStyle::Area && n > 1 {
                        PAD_X + (idx as f32 / (n - 1) as f32) * inner_w
                    } else {
                        PAD_X + (idx as f32 + 0.5) * slot_w
                    };
                    let tx = (center - tw * 0.5).clamp(PAD_X, w - PAD_X - tw);
                    painter.text(label_font, (tx, baseline_y + 5.0), text, p.t3);
                }
            }
        });

    state.last_rect = resp.rect();

    if resp.clicked() {
        if let Some(idx) = next_hover {
            if let Some(pt) = points.get(idx) {
                return if selected_bucket == Some(pt.key) {
                    Some(None)
                } else {
                    Some(Some(pt.key))
                };
            }
        }
    }
    None
}

fn draw_dot(painter: &mut cpui::Painter<'_>, x: f32, y: f32, color: Color, ring: Color) {
    painter.rounded(Rect::new(x - 4.5, y - 4.5, 9.0, 9.0), 4.5, ring);
    painter.rounded(Rect::new(x - 3.0, y - 3.0, 6.0, 6.0), 3.0, color);
}

/// Fritsch-Carlson monotonic cubic spline so curves never overshoot below baseline.
fn build_monotone_area_paths(
    xs: &[f32],
    ys: &[f32],
    pad_top: f32,
    baseline_y: f32,
) -> (Path, Path) {
    let n = xs.len();
    let mut line = Path::new();
    let mut area = Path::new();
    if n < 2 {
        return (line, area);
    }

    let mut secants = Vec::with_capacity(n - 1);
    for i in 0..n - 1 {
        let dx = (xs[i + 1] - xs[i]).max(1e-3);
        secants.push((ys[i + 1] - ys[i]) / dx);
    }

    let mut tangents = vec![0.0_f32; n];
    tangents[0] = secants[0];
    tangents[n - 1] = secants[n - 2];
    for i in 1..n - 1 {
        let s0 = secants[i - 1];
        let s1 = secants[i];
        if s0 * s1 <= 0.0 {
            tangents[i] = 0.0;
        } else {
            let avg = (s0 + s1) * 0.5;
            let bound = 3.0 * s0.abs().min(s1.abs());
            tangents[i] = avg.clamp(-bound, bound);
        }
    }

    line.move_to(xs[0], ys[0]);
    area.move_to(xs[0], baseline_y);
    area.line_to(xs[0], ys[0]);

    for i in 0..n - 1 {
        let dx = xs[i + 1] - xs[i];
        let third = dx / 3.0;
        let cx1 = xs[i] + third;
        let cy1 = (ys[i] + tangents[i] * third).clamp(pad_top, baseline_y);
        let cx2 = xs[i + 1] - third;
        let cy2 = (ys[i + 1] - tangents[i + 1] * third).clamp(pad_top, baseline_y);
        line.cubic_to(cx1, cy1, cx2, cy2, xs[i + 1], ys[i + 1]);
        area.cubic_to(cx1, cy1, cx2, cy2, xs[i + 1], ys[i + 1]);
    }

    area.line_to(xs[n - 1], baseline_y);
    area.close();
    (line, area)
}
