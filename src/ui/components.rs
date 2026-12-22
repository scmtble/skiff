use crate::k8s::resources::StatusSeverity;
use crate::theme::{ThemePalette, hash_context_index};
use gpui::{AnyElement, Div, Hsla, SharedString, Stateful, Svg, div, prelude::*, px, svg};

pub fn icon_svg(path: impl Into<SharedString>, size_px: f32, color: Hsla) -> Svg {
    svg()
        .path(path.into())
        .size(px(size_px))
        .text_color(color)
        .flex_shrink_0()
}

pub fn status_dot(severity: StatusSeverity, size_px: f32, theme: &ThemePalette) -> Div {
    let (_, _, _, dot) = theme.severity_colors(severity);
    div()
        .size(px(size_px))
        .rounded_full()
        .bg(dot)
        .flex_shrink_0()
}

pub fn status_badge(label: impl Into<SharedString>, severity: StatusSeverity, theme: &ThemePalette) -> Div {
    let (bg, border, text, dot) = theme.severity_colors(severity);
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .px(px(7.0))
        .py(px(1.5))
        .rounded_full()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(text)
        .text_size(px(11.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(div().size(px(5.5)).rounded_full().bg(dot).flex_shrink_0())
        .child(label.into())
}

pub fn context_pill(name: &str, custom_color: Option<usize>, theme: &ThemePalette) -> Div {
    let idx = custom_color.unwrap_or_else(|| hash_context_index(name));
    let (bg, border, text) = theme.cluster_color(idx);
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(text)
        .text_size(px(11.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .child(name.to_string())
}

pub fn key_hint(keys: &[&str], theme: &ThemePalette) -> Div {
    let mut row = div().flex().items_center().gap(px(2.0)).flex_shrink_0();
    for k in keys {
        row = row.child(
            div()
                .px(px(4.0))
                .py(px(0.5))
                .rounded(px(3.0))
                .bg(theme.bg_muted)
                .border_1()
                .border_color(theme.border_default)
                .text_color(theme.text_subtle)
                .text_size(px(10.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(k.to_string()),
        );
    }
    row
}

pub fn btn_primary(id: impl Into<SharedString>, label: impl Into<SharedString>, theme: &ThemePalette) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(theme.brand_600)
        .hover(|s| s.bg(theme.brand_700))
        .active(|s| s.bg(theme.brand_800))
        .text_color(theme.text_on_color)
        .text_size(px(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .whitespace_nowrap()
        .child(label.into())
}

pub fn btn_outline(id: impl Into<SharedString>, label: impl Into<SharedString>, theme: &ThemePalette) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(theme.bg_card)
        .hover(|s| s.bg(theme.bg_muted))
        .border_1()
        .border_color(theme.border_default)
        .text_color(theme.text_default)
        .text_size(px(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .whitespace_nowrap()
        .child(label.into())
}

pub fn btn_danger(id: impl Into<SharedString>, label: impl Into<SharedString>, theme: &ThemePalette) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(theme.danger_bg)
        .hover(|s| s.bg(theme.danger_bg_hover))
        .text_color(theme.text_on_color)
        .text_size(px(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .whitespace_nowrap()
        .child(label.into())
}

pub fn btn_ghost(id: impl Into<SharedString>, theme: &ThemePalette) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .px(px(7.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .hover(|s| s.bg(theme.bg_hover))
        .active(|s| s.bg(theme.bg_pressed))
        .text_color(theme.text_muted)
        .text_size(px(12.0))
        .cursor_pointer()
        .whitespace_nowrap()
}

pub fn card_container(theme: &ThemePalette) -> Div {
    div()
        .bg(theme.bg_card)
        .border_1()
        .border_color(theme.border_card)
        .rounded(px(8.0))
}

pub fn progress_bar(ratio: f32, color: Hsla, theme: &ThemePalette) -> Div {
    let clamped = ratio.clamp(0.0, 1.0);
    div()
        .w_full()
        .h(px(6.0))
        .rounded_full()
        .bg(theme.bg_muted)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(color)
                .w(gpui::relative(clamped)),
        )
}

pub fn empty_state(
    icon: &'static str,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    theme: &ThemePalette,
) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .py(px(40.0))
        .px(px(24.0))
        .child(
            div()
                .p(px(10.0))
                .rounded_full()
                .bg(theme.bg_muted)
                .child(icon_svg(icon, 20.0, theme.icon_muted)),
        )
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_default)
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme.text_subtle)
                .child(subtitle.into()),
        )
}

pub fn chip(label: impl Into<SharedString>, theme: &ThemePalette) -> AnyElement {
    div()
        .flex()
        .items_center()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(theme.bg_muted)
        .border_1()
        .border_color(theme.border_default)
        .text_color(theme.text_muted)
        .text_size(px(11.0))
        .child(label.into())
        .into_any_element()
}
