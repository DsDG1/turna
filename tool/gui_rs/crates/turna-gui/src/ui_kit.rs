//! Reusable Turna Desktop IDE UI Kit components:
//! - Calm, low-chroma surface hierarchy with soft local background differentiation (淡色局部背景区分)
//! - Stepless responsive layout primitives (`responsive_two_col`, `responsive_split_sidebar`,
//!   `responsive_grid_cards`, `responsive_action_row`, `responsive_window`, `clamped_width`)
//! - Primary / Secondary / Ghost / Danger / Subtle buttons with embedded Lucide SVG icons
//! - Soft-tinted badges, quiet Segmented Control, Surface Cards, Fluid KPI Tiles, Empty States
//! - Activity Bar rail item and non-blocking Toast notification overlay

use std::time::{Duration, Instant};

use egui::{
    Align2, Area, Button, Color32, Context, CornerRadius, Frame, Margin, Order, Rect, Response,
    RichText, Sense, Stroke, Ui, Vec2,
};

use crate::icons::Icon;
use crate::theme::{blend_color, palette, soft_tint};

// ---------------------------------------------------------------------------
// Color Legibility Helper
// ---------------------------------------------------------------------------

/// Compute a readable foreground color derived from `accent` on a soft local background.
pub fn readable_tint_fg(accent: Color32, is_dark: bool) -> Color32 {
    let luma =
        0.299 * (accent.r() as f32) + 0.587 * (accent.g() as f32) + 0.114 * (accent.b() as f32);
    if is_dark {
        if luma < 150.0 {
            blend_color(accent, Color32::WHITE, 0.36)
        } else {
            accent
        }
    } else if luma > 140.0 {
        blend_color(accent, Color32::BLACK, 0.28)
    } else {
        accent
    }
}

// ---------------------------------------------------------------------------
// Responsive Layout Primitives (无极调节自适应)
// ---------------------------------------------------------------------------

/// Clamp a preferred widget width to the current available width while respecting a minimum floor.
pub fn clamped_width(ui: &Ui, preferred: f32, min_width: f32) -> f32 {
    let avail = ui.available_width().max(min_width);
    preferred.min(avail).max(min_width.min(avail))
}

/// Clamp a field width while reserving space for trailing inline buttons/labels.
pub fn clamped_field_width(ui: &Ui, preferred: f32, reserve_right: f32) -> f32 {
    let avail = (ui.available_width() - reserve_right).max(80.0);
    preferred.min(avail)
}

/// Compute a responsive scroll-area height that adapts cleanly as the window or dialog resizes.
pub fn flexible_scroll_height(ui: &Ui, reserve_bottom: f32, min_height: f32) -> f32 {
    (ui.available_height() - reserve_bottom).max(min_height)
}

/// Build an `egui::Window` whose default and maximum dimensions stay clamped inside the viewport,
/// ensuring dialogs remain usable at any stepless window size.
pub fn responsive_window<'a>(
    title: impl Into<egui::WidgetText>,
    ctx: &Context,
    default_size: [f32; 2],
) -> egui::Window<'a> {
    let screen = ctx.content_rect().size();
    let max_w = (screen.x - 24.0).max(280.0);
    let max_h = (screen.y - 36.0).max(220.0);
    let def_w = default_size[0].min(max_w);
    let def_h = default_size[1].min(max_h);
    egui::Window::new(title)
        .default_size([def_w, def_h])
        .max_size([max_w, max_h])
}

/// Two-pane adaptive container: renders side-by-side columns when `available_width >= breakpoint`,
/// and smoothly stacks vertically when narrower. Passes `col = 0` (left/top) and `col = 1` (right/bottom)
/// to a single closure so callers can freely share `&mut` state without borrow conflicts.
pub fn responsive_two_col(
    ui: &mut Ui,
    breakpoint: f32,
    mut render_col: impl FnMut(&mut Ui, usize),
) {
    let avail = ui.available_width();
    if avail >= breakpoint {
        let gap = 12.0;
        let col_w = ((avail - gap) * 0.5).max(160.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(
                Vec2::new(col_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_width(col_w);
                    ui.set_max_width(col_w);
                    render_col(ui, 0);
                },
            );
            ui.allocate_ui_with_layout(
                Vec2::new(col_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_width(col_w);
                    ui.set_max_width(col_w);
                    render_col(ui, 1);
                },
            );
        });
    } else {
        render_col(ui, 0);
        ui.add_space(10.0);
        render_col(ui, 1);
    }
}

/// Adaptive sidebar + fluid content split (replaces broken `ui.columns(2)` sidebars).
/// Renders a true `sidebar_width` left rail + remaining-width body when `available_width >= breakpoint`,
/// and collapses to a top wrapped navigation band + full-width body when narrower.
/// Calls `render_part(ui, true)` for navigation and `render_part(ui, false)` for content.
pub fn responsive_split_sidebar(
    ui: &mut Ui,
    sidebar_width: f32,
    breakpoint: f32,
    mut render_part: impl FnMut(&mut Ui, bool),
) {
    let p = palette(ui.ctx());
    let avail = ui.available_width();
    if avail >= breakpoint {
        let gap = 12.0;
        let content_w = (avail - sidebar_width - gap).max(200.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            Frame::new()
                .fill(p.bg_sidebar)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_width((sidebar_width - 12.0).max(100.0));
                    render_part(ui, true);
                });
            ui.allocate_ui_with_layout(
                Vec2::new(content_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(content_w);
                    render_part(ui, false);
                },
            );
        });
    } else {
        Frame::new()
            .fill(p.bg_sidebar)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width((avail - 16.0).max(120.0));
                ui.horizontal_wrapped(|ui| {
                    render_part(ui, true);
                });
            });
        ui.add_space(8.0);
        render_part(ui, false);
    }
}

/// Fluid N-column card grid that adapts column count continuously (`1..=max_cols`) from `available_width`.
pub fn responsive_grid_cards(
    ui: &mut Ui,
    min_card_width: f32,
    max_cols: usize,
    count: usize,
    mut render_card: impl FnMut(&mut Ui, usize),
) {
    if count == 0 {
        return;
    }
    let gap = 10.0;
    let avail = ui.available_width().max(120.0);
    let cols = (((avail + gap) / (min_card_width + gap)).floor() as usize)
        .clamp(1, max_cols.max(1))
        .min(count);
    let col_w = ((avail - gap * (cols.saturating_sub(1) as f32)) / (cols as f32)).max(110.0);

    let mut idx = 0;
    while idx < count {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for c in 0..cols {
                let item_idx = idx + c;
                if item_idx >= count {
                    break;
                }
                ui.allocate_ui_with_layout(
                    Vec2::new(col_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(col_w);
                        render_card(ui, item_idx);
                    },
                );
            }
        });
        idx += cols;
        if idx < count {
            ui.add_space(gap);
        }
    }
}

/// Adaptive header/action bar: places `left` and right-aligned `right` on one row when wide enough,
/// and smoothly stacks `right` into a wrapped row underneath when narrow (preventing collisions).
pub fn responsive_action_row(
    ui: &mut Ui,
    breakpoint: f32,
    left: impl FnOnce(&mut Ui),
    right: impl FnOnce(&mut Ui),
) {
    if ui.available_width() >= breakpoint {
        ui.horizontal(|ui| {
            left(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                right(ui);
            });
        });
    } else {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal_wrapped(|ui| {
                left(ui);
            });
            ui.horizontal_wrapped(|ui| {
                right(ui);
            });
        });
    }
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

pub fn primary_button(ui: &mut Ui, icon: Option<Icon>, label: &str) -> Response {
    let p = palette(ui.ctx());
    let text = RichText::new(label).color(Color32::WHITE).strong();
    let btn = match icon {
        Some(ic) => Button::image_and_text(ic.widget(14.5, Color32::WHITE), text),
        None => Button::new(text),
    }
    .fill(p.accent)
    .stroke(Stroke::new(1.0_f32, p.accent_hover))
    .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

pub fn secondary_button(ui: &mut Ui, icon: Option<Icon>, label: &str) -> Response {
    let p = palette(ui.ctx());
    let text = RichText::new(label).color(p.text);
    let btn = match icon {
        Some(ic) => Button::image_and_text(ic.widget(14.5, p.text_secondary), text),
        None => Button::new(text),
    }
    .fill(p.bg_elevated)
    .stroke(Stroke::new(1.0_f32, p.border_subtle))
    .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

pub fn ghost_button(ui: &mut Ui, icon: Option<Icon>, label: &str) -> Response {
    let p = palette(ui.ctx());
    let text = RichText::new(label).color(p.text_secondary);
    let btn = match icon {
        Some(ic) => Button::image_and_text(ic.widget(14.5, p.text_secondary), text),
        None => Button::new(text),
    }
    .fill(Color32::TRANSPARENT)
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

pub fn danger_button(ui: &mut Ui, icon: Option<Icon>, label: &str) -> Response {
    let p = palette(ui.ctx());
    let fg = readable_tint_fg(p.danger, p.is_dark());
    let text = RichText::new(label).color(fg).strong();
    let btn = match icon {
        Some(ic) => Button::image_and_text(ic.widget(14.5, fg), text),
        None => Button::new(text),
    }
    .fill(p.soft_chip_bg(p.danger))
    .stroke(Stroke::new(1.0_f32, soft_tint(p.danger, 64)))
    .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

pub fn accent_subtle_button(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    accent: Color32,
) -> Response {
    let p = palette(ui.ctx());
    let fg = readable_tint_fg(accent, p.is_dark());
    let text = RichText::new(label).color(fg).strong();
    let btn = match icon {
        Some(ic) => Button::image_and_text(ic.widget(14.0, fg), text),
        None => Button::new(text),
    }
    .fill(p.soft_chip_bg(accent))
    .stroke(Stroke::new(1.0_f32, soft_tint(accent, 48)))
    .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

pub fn icon_only_button(ui: &mut Ui, icon: Icon, size: f32, active: bool) -> Response {
    let p = palette(ui.ctx());
    let tint = if active {
        p.accent_text
    } else {
        p.text_secondary
    };
    let fill = if active {
        p.soft_chip_bg(p.accent)
    } else {
        Color32::TRANSPARENT
    };
    let btn = Button::image(icon.widget(size, tint))
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

// ---------------------------------------------------------------------------
// Soft Badges & Segmented Control
// ---------------------------------------------------------------------------

/// Quiet soft-tinted badge (replaces heavy solid saturated color blocks).
pub fn pill_badge(ui: &mut Ui, text: &str, bg: Color32, fg: Color32) {
    let p = palette(ui.ctx());
    let (resolved_bg, resolved_fg) = if fg == Color32::WHITE {
        (p.soft_chip_bg(bg), readable_tint_fg(bg, p.is_dark()))
    } else {
        (bg, fg)
    };
    Frame::new()
        .fill(resolved_bg)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(resolved_fg));
        });
}

/// Low-chroma localized soft tag with no heavy outline.
pub fn soft_badge(ui: &mut Ui, text: &str, tint: Color32) {
    let p = palette(ui.ctx());
    let fg = readable_tint_fg(tint, p.is_dark());
    Frame::new()
        .fill(p.soft_chip_bg(tint))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(fg));
        });
}

/// Calm recessed segmented tab switcher using elevated neutral active surface (no loud solid block).
pub fn segmented_tabs<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    items: &[(T, Option<Icon>, &str)],
) -> bool {
    let p = palette(ui.ctx());
    let mut changed = false;
    Frame::new()
        .fill(p.bg_input)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 2.0);
                for &(val, icon, label) in items {
                    let active = *current == val;
                    let fg = if active { p.text } else { p.text_secondary };
                    let text = if active {
                        RichText::new(label).size(12.5).strong().color(fg)
                    } else {
                        RichText::new(label).size(12.5).color(fg)
                    };
                    let btn = match icon {
                        Some(ic) => Button::image_and_text(
                            ic.widget(13.5, if active { p.accent_text } else { p.text_muted }),
                            text,
                        ),
                        None => Button::new(text),
                    }
                    .fill(if active {
                        p.bg_elevated
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if active {
                        Stroke::new(1.0_f32, p.border_subtle)
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(6));
                    if ui.add(btn).clicked() && !active {
                        *current = val;
                        changed = true;
                    }
                }
            });
        });
    changed
}

// ---------------------------------------------------------------------------
// Cards, Toolbar Groups, KPI Tiles & Empty State (淡色局部背景区分)
// ---------------------------------------------------------------------------

/// Soft borderless pill container for gently grouping related controls in a toolbar.
pub fn toolbar_group<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui.ctx());
    Frame::new()
        .fill(p.bg_surface)
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(5, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                add_contents(ui)
            })
            .inner
        })
        .inner
}

/// Distinct soft-tinted inset section container inside a sidebar or workspace pane.
pub fn inset_panel<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui.ctx());
    Frame::new()
        .fill(p.bg_surface)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, add_contents)
        .inner
}

/// Primary grouped content surface with soft local background differentiation.
pub fn surface_card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui.ctx());
    Frame::new()
        .fill(p.bg_surface)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(12))
        .show(ui, add_contents)
        .inner
}

/// Elevated surface card for focal preview stages and hero cards.
pub fn elevated_card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui.ctx());
    Frame::new()
        .fill(p.bg_elevated)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, add_contents)
        .inner
}

/// Calm locally tinted section block without harsh stripes or heavy borders.
pub fn accent_card<R>(ui: &mut Ui, accent: Color32, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui.ctx());
    Frame::new()
        .fill(p.soft_surface(accent))
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, add_contents)
        .inner
}

/// Domain-aware Pane Header strip using soft local background differentiation and stepless
/// responsive wrapping so title and actions never collide on narrow panes.
pub fn pane_header(
    ui: &mut Ui,
    accent: Color32,
    icon: Icon,
    title: &str,
    subtitle: Option<&str>,
    add_right: impl FnOnce(&mut Ui),
) {
    let p = palette(ui.ctx());
    let icon_fg = readable_tint_fg(accent, p.is_dark());
    let avail = ui.available_width();
    let stacked = avail < 520.0;

    Frame::new()
        .fill(p.soft_header(accent))
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let draw_title = |ui: &mut Ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (med_rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                    ui.painter().rect_filled(
                        med_rect,
                        CornerRadius::same(7),
                        p.soft_chip_bg(accent),
                    );
                    let icon_rect = Rect::from_center_size(med_rect.center(), Vec2::splat(15.0));
                    icon.widget(15.0, icon_fg).paint_at(ui, icon_rect);

                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(
                            egui::Label::new(
                                RichText::new(title).size(14.5).strong().color(p.text),
                            )
                            .truncate(),
                        );
                        if let Some(sub) = subtitle {
                            if avail >= 280.0 {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(sub).size(11.0).color(p.text_muted),
                                    )
                                    .truncate(),
                                );
                            }
                        }
                    });
                });
            };

            if stacked {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    draw_title(ui);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                        add_right(ui);
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    draw_title(ui);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        add_right(ui);
                    });
                });
            }
        });
}

/// Two-zone card with a softly tinted header band and clean hairline separator (no heavy left bar).
pub fn titled_card<R>(
    ui: &mut Ui,
    accent: Color32,
    title: &str,
    badge: Option<&str>,
    add_right: impl FnOnce(&mut Ui),
    add_body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let p = palette(ui.ctx());
    let stacked = ui.available_width() < 360.0;

    Frame::new()
        .fill(p.bg_surface)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(0))
        .show(ui, |ui| {
            let hdr = Frame::new()
                .fill(p.soft_header(accent))
                .corner_radius(CornerRadius {
                    nw: 8,
                    ne: 8,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    if stacked {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(title).size(13.5).strong().color(p.text));
                                if let Some(b) = badge {
                                    soft_badge(ui, b, accent);
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                add_right(ui);
                            });
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(title).size(13.5).strong().color(p.text));
                            if let Some(b) = badge {
                                soft_badge(ui, b, accent);
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    add_right(ui);
                                },
                            );
                        });
                    }
                })
                .response;

            ui.painter().line_segment(
                [hdr.rect.left_bottom(), hdr.rect.right_bottom()],
                Stroke::new(1.0_f32, p.border_subtle),
            );

            Frame::new()
                .inner_margin(Margin::same(12))
                .show(ui, add_body)
                .inner
        })
        .inner
}

/// Compact section divider header with a subtle 5px colored dot + strong label.
pub fn section_eyebrow(ui: &mut Ui, label: &str, accent: Color32) {
    let p = palette(ui.ctx());
    ui.horizontal(|ui| {
        let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
        ui.painter().circle_filled(dot_rect.center(), 2.8, accent);
        ui.label(
            RichText::new(label)
                .size(12.0)
                .strong()
                .color(p.text_secondary),
        );
    });
}

/// Calm two-tone metric badge using soft local surface tint (no harsh border or saturated text).
pub fn stat_pill(ui: &mut Ui, accent: Color32, label: &str, value: &str) {
    let p = palette(ui.ctx());
    Frame::new()
        .fill(p.soft_chip_bg(accent))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 2.6, accent);
                ui.label(RichText::new(label).size(11.0).color(p.text_secondary));
                ui.label(RichText::new(value).size(11.5).strong().color(p.text));
            });
        });
}

/// Responsive rounded progress bar with `bg_input` track and soft colored fill.
/// Automatically clamps `bar_width` to fit narrow panes without clipping.
pub fn progress_bar_styled(
    ui: &mut Ui,
    fraction: f32,
    fill_color: Color32,
    right_text: &str,
    bar_width: f32,
) {
    let p = palette(ui.ctx());
    let clamped = fraction.clamp(0.0, 1.0);
    let reserve = if right_text.is_empty() { 8.0 } else { 116.0 };
    let actual_w = clamped_field_width(ui, bar_width, reserve).max(60.0);

    ui.horizontal_wrapped(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(actual_w, 8.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::same(255), p.bg_input);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(255),
            Stroke::new(1.0_f32, p.border_subtle),
            egui::StrokeKind::Inside,
        );
        if clamped > 0.0 {
            let fill_w = (rect.width() * clamped).max(5.0).min(rect.width());
            let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
            ui.painter()
                .rect_filled(fill_rect, CornerRadius::same(255), fill_color);
        }
        if !right_text.is_empty() {
            ui.label(RichText::new(right_text).size(11.5).color(p.text_secondary));
        }
    });
}

/// Horizontal clickable stepper with calm soft local backgrounds instead of loud rings.
pub fn step_indicator(
    ui: &mut Ui,
    current: usize,
    steps: &[(&str, &str)],
    accent: Color32,
) -> Option<usize> {
    let p = palette(ui.ctx());
    let accent_fg = readable_tint_fg(accent, p.is_dark());
    let mut clicked_idx = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
        for (idx, (title, sub)) in steps.iter().enumerate() {
            let is_active = idx == current;
            let is_done = idx < current;
            let fill = if is_active {
                p.soft_chip_bg(accent)
            } else if is_done {
                p.soft_surface(p.success)
            } else {
                p.bg_surface
            };
            let stroke_col = if is_active {
                soft_tint(accent, 90)
            } else {
                p.border_subtle
            };

            let item_resp = Frame::new()
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, stroke_col))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(9, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (circle_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                        if is_active {
                            ui.painter()
                                .circle_filled(circle_rect.center(), 9.0, accent);
                            ui.painter().text(
                                circle_rect.center(),
                                Align2::CENTER_CENTER,
                                format!("{}", idx + 1),
                                egui::FontId::proportional(10.5),
                                Color32::WHITE,
                            );
                        } else if is_done {
                            ui.painter().circle_filled(
                                circle_rect.center(),
                                9.0,
                                p.soft_chip_bg(p.success),
                            );
                            ui.painter().text(
                                circle_rect.center(),
                                Align2::CENTER_CENTER,
                                "✓",
                                egui::FontId::proportional(10.5),
                                readable_tint_fg(p.success, p.is_dark()),
                            );
                        } else {
                            ui.painter().circle_stroke(
                                circle_rect.center(),
                                8.5,
                                Stroke::new(1.0_f32, p.border_strong),
                            );
                            ui.painter().text(
                                circle_rect.center(),
                                Align2::CENTER_CENTER,
                                format!("{}", idx + 1),
                                egui::FontId::proportional(10.0),
                                p.text_muted,
                            );
                        }

                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(*title).size(12.0).strong().color(
                                if is_active {
                                    accent_fg
                                } else if is_done {
                                    p.text
                                } else {
                                    p.text_secondary
                                },
                            ));
                            if !sub.is_empty() {
                                ui.label(RichText::new(*sub).size(10.0).color(p.text_muted));
                            }
                        });
                    });
                })
                .response
                .interact(Sense::click());
            if item_resp.clicked() {
                clicked_idx = Some(idx);
            }
        }
    });
    clicked_idx
}

/// Clickable breadcrumb trail separated by `›` with optional subtle colored dots.
pub fn breadcrumb_bar(ui: &mut Ui, items: &[(&str, Option<Color32>)]) -> Option<usize> {
    let p = palette(ui.ctx());
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let last = items.len().saturating_sub(1);
        for (idx, (label, dot)) in items.iter().enumerate() {
            if let Some(col) = dot {
                let (dr, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(dr.center(), 2.6, *col);
            }
            let is_last = idx == last;
            let text = if is_last {
                RichText::new(*label).size(12.0).strong().color(p.text)
            } else {
                RichText::new(*label).size(12.0).color(p.text_secondary)
            };
            let resp = ui.add(egui::Label::new(text).sense(if is_last {
                Sense::hover()
            } else {
                Sense::click()
            }));
            if !is_last && resp.clicked() {
                clicked = Some(idx);
            }
            if !is_last {
                ui.label(RichText::new("›").size(12.0).color(p.text_muted));
            }
        }
    });
    clicked
}

/// Calm KPI stat tile using soft local background differentiation (no heavy top stripe).
pub fn kpi_tile(ui: &mut Ui, label: &str, value: &str, accent: Color32, sub: Option<&str>) {
    let p = palette(ui.ctx());
    Frame::new()
        .fill(p.soft_surface(accent))
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(13, 10))
        .show(ui, |ui| {
            let min_w = ui.available_width().clamp(96.0, 118.0);
            ui.set_min_width(min_w);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    let (dr, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                    ui.painter().circle_filled(dr.center(), 2.8, accent);
                    ui.label(RichText::new(label).size(11.5).color(p.text_secondary));
                });
                ui.label(RichText::new(value).size(21.0).strong().color(p.text));
                if let Some(s) = sub {
                    ui.label(RichText::new(s).size(10.5).color(p.text_muted));
                }
            });
        });
}

pub fn empty_state(ui: &mut Ui, icon: Icon, title: &str, subtitle: &str) {
    let p = palette(ui.ctx());
    ui.vertical_centered(|ui| {
        ui.add_space(36.0);
        let (med_rect, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
        ui.painter()
            .circle_filled(med_rect.center(), 28.0, p.soft_chip_bg(p.accent));
        let icon_rect = Rect::from_center_size(med_rect.center(), Vec2::splat(26.0));
        icon.widget(26.0, p.accent_text).paint_at(ui, icon_rect);
        ui.add_space(10.0);
        ui.label(RichText::new(title).size(15.5).strong().color(p.text));
        ui.add_space(4.0);
        ui.label(RichText::new(subtitle).size(12.5).color(p.text_secondary));
    });
}

// ---------------------------------------------------------------------------
// Activity Bar Rail Item (adaptive width, calm soft local highlight)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn activity_rail_item(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    accent: Color32,
    active: bool,
    open: bool,
    badge_count: usize,
    badge_color: Color32,
    tooltip: &str,
) -> Response {
    let p = palette(ui.ctx());
    let compact_rail = ui.available_width() < 44.0;
    let desired = if compact_rail {
        Vec2::new(36.0, 36.0)
    } else {
        Vec2::new(46.0, 46.0)
    };
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = resp.hovered();

    let bg = if active {
        p.soft_chip_bg(accent)
    } else if hovered {
        p.bg_hover
    } else if open {
        p.soft_surface(accent)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);

    if active {
        let indicator = Rect::from_min_max(
            egui::pos2(rect.left() - 3.0, rect.top() + 10.0),
            egui::pos2(rect.left() - 0.5, rect.bottom() - 10.0),
        );
        ui.painter()
            .rect_filled(indicator, CornerRadius::same(2), accent);
    } else if open {
        ui.painter().circle_filled(
            egui::pos2(rect.left() + 3.0, rect.center().y),
            2.0,
            soft_tint(accent, 180),
        );
    }

    let active_fg = readable_tint_fg(accent, p.is_dark());
    let tint = if active {
        active_fg
    } else if hovered {
        p.text
    } else if open {
        p.text_secondary
    } else {
        p.text_muted
    };

    if compact_rail {
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(17.5));
        icon.widget(17.5, tint).paint_at(ui, icon_rect);
    } else {
        let icon_rect = Rect::from_center_size(
            egui::pos2(rect.center().x, rect.top() + 16.5),
            Vec2::splat(17.5),
        );
        icon.widget(17.5, tint).paint_at(ui, icon_rect);

        ui.painter().text(
            egui::pos2(rect.center().x, rect.bottom() - 9.5),
            Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(9.5),
            tint,
        );
    }

    if badge_count > 0 {
        let badge_pos = egui::pos2(rect.right() - 7.0, rect.top() + 7.5);
        ui.painter().circle_filled(badge_pos, 7.0, badge_color);
        let btxt = if badge_count > 99 {
            "99".to_string()
        } else {
            badge_count.to_string()
        };
        ui.painter().text(
            badge_pos,
            Align2::CENTER_CENTER,
            btxt,
            egui::FontId::proportional(8.5),
            Color32::WHITE,
        );
    }

    resp.on_hover_text(tooltip)
}

// ---------------------------------------------------------------------------
// Toast Notification Overlay (soft local background tint, no heavy stripe)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ToastKind {
    Info,
    Success,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct ToastItem {
    pub message: String,
    pub kind: ToastKind,
    pub created_at: Instant,
}

#[derive(Default)]
pub struct ToastManager {
    items: Vec<ToastItem>,
}

impl ToastManager {
    pub fn push(&mut self, message: impl Into<String>, kind: ToastKind) {
        self.items.push(ToastItem {
            message: message.into(),
            kind,
            created_at: Instant::now(),
        });
        if self.items.len() > 4 {
            self.items.remove(0);
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.items
            .retain(|t| t.created_at.elapsed() < Duration::from_secs(4));
        if self.items.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let p = palette(ctx);
        let max_toast_w = (ctx.content_rect().width() - 36.0).clamp(200.0, 420.0);
        Area::new(egui::Id::unique("turna_toast_overlay"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -38.0))
            .order(Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(max_toast_w);
                ui.vertical(|ui| {
                    for toast in &self.items {
                        let (accent, icon) = match toast.kind {
                            ToastKind::Info => (p.accent_text, Icon::Info),
                            ToastKind::Success => (p.success, Icon::CheckCircle),
                            ToastKind::Warn => (p.warn, Icon::AlertTriangle),
                            ToastKind::Error => (p.danger, Icon::AlertCircle),
                        };
                        Frame::new()
                            .fill(p.soft_surface(accent))
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(
                                        icon.widget(15.0, readable_tint_fg(accent, p.is_dark())),
                                    );
                                    ui.label(
                                        RichText::new(&toast.message).size(12.5).color(p.text),
                                    );
                                });
                            });
                        ui.add_space(6.0);
                    }
                });
            });
    }
}
