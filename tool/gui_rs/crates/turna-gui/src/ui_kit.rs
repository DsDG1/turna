//! Reusable Turna Desktop IDE UI Kit components:
//! - Primary / Secondary / Ghost / Danger buttons with embedded Lucide SVG icons
//! - Pill badges, Segmented control bar, Surface Cards, KPI Tiles, Empty States
//! - Activity Bar rail item with left 3px Teal active indicator & unread badge
//! - Non-blocking Toast notification overlay
//!
//! Mirrors `tool/gui/src/widgets/ui/*`.

use std::time::{Duration, Instant};

use egui::{
    Align2, Area, Button, Color32, CornerRadius, Frame, Margin, Order, Rect, Response, RichText,
    Sense, Stroke, Ui, Vec2,
};

use crate::icons::Icon;
use crate::theme::palette;

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

pub fn primary_button(ui: &mut Ui, icon: Option<Icon>, label: &str) -> Response {
    let p = palette(ui.ctx());
    let text = RichText::new(label).color(Color32::WHITE).strong();
    let btn = match icon {
        Some(ic) => Button::image_and_text(ic.widget(15.0, Color32::WHITE), text),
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
        Some(ic) => Button::image_and_text(ic.widget(15.0, p.text_secondary), text),
        None => Button::new(text),
    }
    .fill(p.bg_elevated)
    .stroke(Stroke::new(1.0_f32, p.border))
    .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

pub fn ghost_button(ui: &mut Ui, icon: Option<Icon>, label: &str) -> Response {
    let p = palette(ui.ctx());
    let text = RichText::new(label).color(p.text_secondary);
    let btn = match icon {
        Some(ic) => Button::image_and_text(ic.widget(15.0, p.text_secondary), text),
        None => Button::new(text),
    }
    .fill(Color32::TRANSPARENT)
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

pub fn icon_only_button(ui: &mut Ui, icon: Icon, size: f32, active: bool) -> Response {
    let p = palette(ui.ctx());
    let tint = if active { p.accent_text } else { p.text_secondary };
    let fill = if active {
        p.accent_subtle
    } else {
        Color32::TRANSPARENT
    };
    let btn = Button::image(icon.widget(size, tint))
        .fill(fill)
        .stroke(if active {
            Stroke::new(1.0_f32, p.accent)
        } else {
            Stroke::NONE
        })
        .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

// ---------------------------------------------------------------------------
// Badges & Segmented Control
// ---------------------------------------------------------------------------

pub fn pill_badge(ui: &mut Ui, text: &str, bg: Color32, fg: Color32) {
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(fg));
        });
}

pub fn soft_badge(ui: &mut Ui, text: &str, tint: Color32) {
    let bg = Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 34);
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 90)))
        .corner_radius(CornerRadius::same(255))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(tint));
        });
}

/// Modern segmented tab switcher (replaces scattered raw `selectable_value` buttons).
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
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for &(val, icon, label) in items {
                    let active = *current == val;
                    let fg = if active { Color32::WHITE } else { p.text_secondary };
                    let text = RichText::new(label).size(12.5).color(fg);
                    let btn = match icon {
                        Some(ic) => Button::image_and_text(ic.widget(14.0, fg), text),
                        None => Button::new(text),
                    }
                    .fill(if active { p.accent } else { Color32::TRANSPARENT })
                    .stroke(Stroke::NONE)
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
// Cards, Toolbar Groups, KPI Tiles & Empty State
// ---------------------------------------------------------------------------

/// Compact pill container for visually grouping related controls in a toolbar.
pub fn toolbar_group<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui.ctx());
    Frame::new()
        .fill(p.bg_surface)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(6, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                add_contents(ui)
            })
            .inner
        })
        .inner
}

/// Distinct inset section container inside a sidebar or workspace pane.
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

pub fn surface_card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui.ctx());
    Frame::new()
        .fill(p.bg_surface)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, add_contents)
        .inner
}

pub fn elevated_card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui.ctx());
    Frame::new()
        .fill(p.bg_elevated)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, add_contents)
        .inner
}

/// KPI stat tile with a crisp 3px colored top accent bar.
pub fn kpi_tile(ui: &mut Ui, label: &str, value: &str, accent: Color32, sub: Option<&str>) {
    let p = palette(ui.ctx());
    let resp = Frame::new()
        .fill(p.bg_surface)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin {
            left: 14,
            right: 14,
            top: 12,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_min_width(118.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(label).size(11.5).color(p.text_secondary));
                ui.add_space(2.0);
                ui.label(RichText::new(value).size(22.0).strong().color(accent));
                if let Some(s) = sub {
                    ui.label(RichText::new(s).size(11.0).color(p.text_muted));
                }
            });
        })
        .response;
    // Draw subtle 3px top accent bar inside card top edge
    let bar = Rect::from_min_max(
        egui::pos2(resp.rect.left() + 10.0, resp.rect.top() + 1.0),
        egui::pos2(resp.rect.right() - 10.0, resp.rect.top() + 3.5),
    );
    ui.painter().rect_filled(bar, CornerRadius::same(2), accent);
}

pub fn empty_state(ui: &mut Ui, icon: Icon, title: &str, subtitle: &str) {
    let p = palette(ui.ctx());
    ui.vertical_centered(|ui| {
        ui.add_space(48.0);
        ui.add(icon.widget(36.0, p.text_muted));
        ui.add_space(10.0);
        ui.label(RichText::new(title).size(16.0).strong().color(p.text));
        ui.add_space(4.0);
        ui.label(RichText::new(subtitle).size(13.0).color(p.text_secondary));
    });
}

// ---------------------------------------------------------------------------
// Activity Bar Rail Item (56px vertical icon + label + 3px left accent indicator)
// ---------------------------------------------------------------------------

#[allow(dead_code)]
pub fn activity_rail_item(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    active: bool,
    badge_count: usize,
    badge_color: Color32,
    tooltip: &str,
) -> Response {
    let p = palette(ui.ctx());
    let desired = Vec2::new(48.0, 50.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = resp.hovered();

    let bg = if active {
        p.accent_subtle
    } else if hovered {
        Color32::from_rgba_unmultiplied(p.text.r(), p.text.g(), p.text.b(), 14)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);

    if active {
        let indicator = Rect::from_min_max(
            egui::pos2(rect.left() - 3.0, rect.top() + 10.0),
            egui::pos2(rect.left() + 0.5, rect.bottom() - 10.0),
        );
        ui.painter()
            .rect_filled(indicator, CornerRadius::same(2), p.accent);
    }

    let tint = if active {
        p.accent_text
    } else if hovered {
        p.text
    } else {
        p.text_secondary
    };

    let icon_rect = Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 19.0),
        Vec2::splat(20.0),
    );
    icon.widget(20.0, tint).paint_at(ui, icon_rect);

    ui.painter().text(
        egui::pos2(rect.center().x, rect.bottom() - 11.0),
        Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(10.5),
        tint,
    );

    if badge_count > 0 {
        let badge_pos = egui::pos2(rect.right() - 8.0, rect.top() + 9.0);
        ui.painter().circle_filled(badge_pos, 8.0, badge_color);
        let btxt = if badge_count > 99 {
            "99".to_string()
        } else {
            badge_count.to_string()
        };
        ui.painter().text(
            badge_pos,
            Align2::CENTER_CENTER,
            btxt,
            egui::FontId::proportional(9.5),
            Color32::WHITE,
        );
    }

    resp.on_hover_text(tooltip)
}

// ---------------------------------------------------------------------------
// Toast Notification Overlay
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
        Area::new(egui::Id::new("turna_toast_overlay"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -40.0))
            .order(Order::Foreground)
            .show(ctx, |ui| {
                ui.vertical(|ui| {
                    for toast in &self.items {
                        let (accent, icon) = match toast.kind {
                            ToastKind::Info => (p.accent_text, Icon::Info),
                            ToastKind::Success => (p.success, Icon::CheckCircle),
                            ToastKind::Warn => (p.warn, Icon::AlertTriangle),
                            ToastKind::Error => (p.danger, Icon::AlertCircle),
                        };
                        let resp = Frame::new()
                            .fill(p.bg_elevated)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin {
                                left: 14,
                                right: 14,
                                top: 9,
                                bottom: 9,
                            })
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add(icon.widget(16.0, accent));
                                    ui.label(RichText::new(&toast.message).size(13.0).color(p.text));
                                });
                            })
                            .response;
                        let strip = Rect::from_min_max(
                            egui::pos2(resp.rect.left() + 1.0, resp.rect.top() + 5.0),
                            egui::pos2(resp.rect.left() + 4.0, resp.rect.bottom() - 5.0),
                        );
                        ui.painter()
                            .rect_filled(strip, CornerRadius::same(2), accent);
                        ui.add_space(6.0);
                    }
                });
            });
    }
}
