//! Reusable Fluent-style widgets for the light theme.

use std::collections::VecDeque;

use audio_dsp::gain_meter::linear_to_db;
use egui::{
    Align, Align2, Color32, CursorIcon, FontId, Layout, Margin, Pos2, Rect, Response, RichText,
    Rounding, Sense, Shape, Stroke, Ui, Vec2,
};

use crate::theme::{self, Icon};

/// White rounded card with a hairline border, locked to the exact available width
/// so child `right_to_left` layouts never overflow past the card or window edge.
pub fn card<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let outer_w = ui.available_width();
    let pad_x = 16.0;
    let pad_y = 13.0;
    egui::Frame::none()
        .fill(theme::CARD)
        .stroke(Stroke::new(1.0_f32, theme::BORDER))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(pad_x, pad_y))
        .show(ui, |ui| {
            let inner_w = (outer_w - pad_x * 2.0 - 2.0).max(180.0);
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            add_contents(ui)
        })
        .inner
}

pub fn section_header(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.add_space(18.0);
    ui.label(
        RichText::new(title)
            .family(theme::semibold())
            .size(15.0)
            .color(theme::TEXT),
    );
    if let Some(s) = subtitle {
        ui.label(RichText::new(s).size(12.5).color(theme::TEXT_SECONDARY));
    }
    ui.add_space(6.0);
}

/// Win11 settings row: title + description on the left, control flush-right inside the card.
pub fn setting_row(
    ui: &mut Ui,
    title: &str,
    desc: Option<&str>,
    control_width: f32,
    control: impl FnOnce(&mut Ui),
) {
    let total_w = ui.available_width();
    let text_w = (total_w - control_width - 16.0).max(100.0);
    ui.horizontal(|ui| {
        ui.set_width(total_w);
        ui.set_max_width(total_w);
        ui.set_min_height(38.0);
        ui.vertical(|ui| {
            ui.set_width(text_w);
            ui.set_max_width(text_w);
            ui.label(RichText::new(title).size(14.0).color(theme::TEXT));
            if let Some(d) = desc {
                ui.label(RichText::new(d).size(12.0).color(theme::TEXT_SECONDARY));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

/// Windows 11 Fluent-styled horizontal slider with exact pixel width allocation.
pub fn fluent_slider(
    ui: &mut Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    width: f32,
) -> Response {
    let w = width.max(60.0);
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::click_and_drag());
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(1e-6);
    let handle_r = 10.0;
    let track_left = rect.left() + handle_r;
    let track_right = (rect.right() - handle_r).max(track_left + 1.0);

    if ui.is_enabled() && (resp.dragged() || resp.clicked()) {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - track_left) / (track_right - track_left)).clamp(0.0, 1.0);
            let mut new_v = min + t * span;
            if step > 0.0 {
                new_v = ((new_v - min) / step).round() * step + min;
            }
            new_v = new_v.clamp(min, max);
            if (new_v - *value).abs() > 1e-5 {
                *value = new_v;
                resp.mark_changed();
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let t = ((*value - min) / span).clamp(0.0, 1.0);
        let cx = track_left + t * (track_right - track_left);
        let cy = rect.center().y;
        let painter = ui.painter();

        // Unfilled track
        let track_rect = Rect::from_min_max(
            Pos2::new(track_left, cy - 2.0),
            Pos2::new(track_right, cy + 2.0),
        );
        painter.rect_filled(track_rect, Rounding::same(2.0), theme::TRACK);

        // Filled left rail
        if cx > track_left + 0.5 {
            let fill_rect = Rect::from_min_max(
                Pos2::new(track_left, cy - 2.0),
                Pos2::new(cx, cy + 2.0),
            );
            let fill_col = if enabled {
                theme::ACCENT
            } else {
                theme::TEXT_TERTIARY
            };
            painter.rect_filled(fill_rect, Rounding::same(2.0), fill_col);
        }

        // Win11 Fluent circular handle: white outer disc + accent inner dot
        let center = Pos2::new(cx, cy);
        painter.circle(
            center,
            handle_r - 0.5,
            Color32::WHITE,
            Stroke::new(1.0_f32, Color32::from_rgb(204, 204, 204)),
        );
        let inner_r = if !enabled {
            4.5
        } else if resp.dragged() {
            4.2
        } else if resp.hovered() {
            6.0
        } else {
            5.0
        };
        let dot_col = if enabled {
            theme::ACCENT
        } else {
            theme::TEXT_TERTIARY
        };
        painter.circle_filled(center, inner_r, dot_col);
    }

    if ui.is_enabled() {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Fluent toggle switch (40x20).
pub fn toggle_switch(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(40.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool(resp.id, *on);
        let hovered = resp.hovered() && ui.is_enabled();
        let painter = ui.painter();
        let radius = rect.height() / 2.0;
        let (fill, stroke, knob) = if *on {
            (
                if hovered { theme::ACCENT_HOVER } else { theme::ACCENT },
                Stroke::NONE,
                Color32::WHITE,
            )
        } else {
            (
                if hovered { theme::SUBTLE } else { Color32::WHITE },
                Stroke::new(1.0_f32, theme::TEXT_SECONDARY),
                theme::TEXT_SECONDARY,
            )
        };
        painter.rect(rect, Rounding::same(radius), fill, stroke);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        let knob_r = if hovered { 7.0 } else { 6.0 };
        painter.circle_filled(Pos2::new(x, rect.center().y), knob_r, knob);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Square icon-only button with hover background.
pub fn icon_button(ui: &mut Ui, icon: Icon, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if resp.is_pointer_button_down_on() {
            painter.rect_filled(rect, Rounding::same(4.0), theme::NAV_SELECTED);
        } else if resp.hovered() {
            painter.rect_filled(rect, Rounding::same(4.0), theme::NAV_HOVER);
        }
        let (font, text) = icon.font_and_text(15.0);
        painter.text(rect.center(), Align2::CENTER_CENTER, text, font, color);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Rounded tile with an icon, used as the leading visual of list rows.
pub fn icon_tile(ui: &mut Ui, icon: Icon, active: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
    let painter = ui.painter();
    let (bg, fg) = if active {
        (theme::ACCENT_SOFT, theme::ACCENT)
    } else {
        (theme::SUBTLE, theme::TEXT_SECONDARY)
    };
    painter.rect_filled(rect, Rounding::same(8.0), bg);
    let (font, text) = icon.font_and_text(18.0);
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, fg);
}

#[allow(dead_code)]
pub fn accent_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE))
            .fill(theme::ACCENT)
            .stroke(Stroke::NONE)
            .rounding(Rounding::same(4.0))
            .min_size(Vec2::new(0.0, 32.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

pub fn standard_button(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    ui.add(
        egui::Button::new(text)
            .fill(Color32::WHITE)
            .stroke(Stroke::new(1.0_f32, theme::BORDER))
            .rounding(Rounding::same(4.0))
            .min_size(Vec2::new(0.0, 32.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

/// Text-only link-style button.
pub fn link_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Label::new(RichText::new(text).size(12.5).color(theme::ACCENT))
            .sense(Sense::click()),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

/// Left navigation item with accent indicator when selected.
pub fn nav_item(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let bg = if selected {
            theme::NAV_SELECTED
        } else if resp.hovered() {
            theme::NAV_HOVER
        } else {
            Color32::TRANSPARENT
        };
        painter.rect_filled(rect, Rounding::same(5.0), bg);
        if selected {
            let bar = Rect::from_center_size(
                Pos2::new(rect.left() + 2.5, rect.center().y),
                Vec2::new(3.0, 16.0),
            );
            painter.rect_filled(bar, Rounding::same(1.5), theme::ACCENT);
        }
        let (font, text) = icon.font_and_text(16.0);
        painter.text(
            Pos2::new(rect.left() + 22.0, rect.center().y),
            Align2::CENTER_CENTER,
            text,
            font,
            theme::TEXT,
        );
        painter.text(
            Pos2::new(rect.left() + 44.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(14.0),
            theme::TEXT,
        );
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Small colored dot + text.
pub fn status_text(ui: &mut Ui, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 14.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.5, color);
        ui.label(RichText::new(text).size(12.5).color(color));
    });
}

/// Thin horizontal audio level meter.
pub fn level_bar(ui: &mut Ui, peak: f32, rms: f32) {
    let width = ui.available_width().max(60.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 4.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, Rounding::same(2.0), theme::TRACK);

    let norm = |a: f32| ((linear_to_db(a) + 60.0) / 60.0).clamp(0.0, 1.0);
    let np = norm(peak);
    let nr = norm(rms);
    let hot = linear_to_db(peak) > -1.0;
    let main = if hot { theme::DANGER } else { theme::ACCENT };

    if np > 0.003 {
        let r = Rect::from_min_size(rect.min, Vec2::new(rect.width() * np, rect.height()));
        painter.rect_filled(r, Rounding::same(2.0), main.gamma_multiply(0.35));
    }
    if nr > 0.003 {
        let r = Rect::from_min_size(rect.min, Vec2::new(rect.width() * nr, rect.height()));
        painter.rect_filled(r, Rounding::same(2.0), main);
    }
}

/// Segmented control. Returns the clicked index.
pub fn segmented(ui: &mut Ui, options: &[&str], selected: Option<usize>) -> Option<usize> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (i, label) in options.iter().enumerate() {
            let is_sel = selected == Some(i);
            let text = if is_sel {
                RichText::new(*label).color(Color32::WHITE)
            } else {
                RichText::new(*label).color(theme::TEXT)
            };
            let btn = egui::Button::new(text)
                .fill(if is_sel { theme::ACCENT } else { Color32::WHITE })
                .stroke(if is_sel {
                    Stroke::NONE
                } else {
                    Stroke::new(1.0_f32, theme::BORDER)
                })
                .rounding(Rounding::same(4.0))
                .min_size(Vec2::new(92.0, 32.0));
            if ui.add(btn).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                clicked = Some(i);
            }
        }
    });
    clicked
}

/// Label + big value block used in diagnostics.
pub fn metric(ui: &mut Ui, label: &str, value: &str, color: Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(label).size(12.0).color(theme::TEXT_SECONDARY));
        ui.label(
            RichText::new(value)
                .family(theme::semibold())
                .size(16.0)
                .color(color),
        );
    });
}

/// Scrolling line chart of buffer headroom (ms) with a dashed target line.
pub fn sparkline(ui: &mut Ui, samples: &VecDeque<f32>, target_ms: f32) {
    let size = Vec2::new(ui.available_width().max(120.0), 56.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect(
        rect,
        Rounding::same(6.0),
        Color32::WHITE,
        Stroke::new(1.0_f32, theme::BORDER),
    );
    let inner = rect.shrink2(Vec2::new(8.0, 8.0));
    let peak = samples.iter().copied().fold(0.0f32, f32::max);
    let max_y = (target_ms * 2.0).max(peak * 1.15).max(8.0);

    let ty = inner.bottom() - (target_ms / max_y).clamp(0.0, 1.0) * inner.height();
    painter.add(Shape::dashed_line(
        &[Pos2::new(inner.left(), ty), Pos2::new(inner.right(), ty)],
        Stroke::new(1.0_f32, theme::TEXT_TERTIARY),
        4.0,
        4.0,
    ));

    if samples.len() >= 2 {
        let step = inner.width() / (samples.len() - 1) as f32;
        let pts: Vec<Pos2> = samples
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                Pos2::new(
                    inner.left() + i as f32 * step,
                    inner.bottom() - (v / max_y).clamp(0.0, 1.0) * inner.height(),
                )
            })
            .collect();
        painter.add(Shape::line(pts, Stroke::new(1.6_f32, theme::ACCENT)));
    }

    painter.text(
        Pos2::new(inner.right(), inner.top()),
        Align2::RIGHT_TOP,
        format!("缓冲余量 · 目标 {target_ms:.1} ms"),
        FontId::proportional(11.0),
        theme::TEXT_TERTIARY,
    );
}

pub fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}
