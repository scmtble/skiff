use crate::k8s::resources::StatusSeverity;
use crate::theme::{ThemePalette, hash_context_index};
use gpui::{AnyElement, Div, Hsla, MouseButton, SharedString, Stateful, Svg, div, prelude::*, px, svg};
use std::cell::Cell;

thread_local! {
    static WINDOW_DRAG_ORIGIN: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
}

/// Prevents an interactive child inside a window header bar from triggering
/// header drag-to-move or double-click-to-maximize.
pub fn no_window_drag<E: InteractiveElement>(el: E) -> E {
    el.on_mouse_down(MouseButton::Left, |_, window, _| {
        window.prevent_default();
    })
}

/// Turns a top header / titlebar container into a window drag + double-click-to-maximize bar:
/// - Double-clicking empty space maximizes/restores the window (`window.zoom_window()`, NOT fullscreen).
/// - Dragging empty space (> 4px) moves the window (`window.start_window_move()`).
/// - Interactive children that call `window.prevent_default()` (`btn_*`, focusable inputs,
///   and elements wrapped with `no_window_drag`) remain unaffected.
pub fn window_header_bar<E: InteractiveElement>(el: E) -> E {
    el.on_mouse_down(MouseButton::Left, |ev, window, _| {
        if window.default_prevented() {
            WINDOW_DRAG_ORIGIN.with(|o| o.set(None));
            return;
        }
        if ev.click_count == 2 {
            WINDOW_DRAG_ORIGIN.with(|o| o.set(None));
            window.zoom_window();
        } else if ev.click_count == 1 {
            WINDOW_DRAG_ORIGIN.with(|o| o.set(Some((f32::from(ev.position.x), f32::from(ev.position.y)))));
        } else {
            WINDOW_DRAG_ORIGIN.with(|o| o.set(None));
        }
    })
    .on_mouse_move(|ev, window, cx| {
        let Some((ox, oy)) = WINDOW_DRAG_ORIGIN.with(|o| o.get()) else {
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            WINDOW_DRAG_ORIGIN.with(|o| o.set(None));
            return;
        }
        let dx = f32::from(ev.position.x) - ox;
        let dy = f32::from(ev.position.y) - oy;
        if dx.hypot(dy) > 4.0 {
            WINDOW_DRAG_ORIGIN.with(|o| o.set(None));
            cx.stop_active_drag(window);
            window.start_window_move();
        }
    })
    .on_mouse_up(MouseButton::Left, |_, _, _| {
        WINDOW_DRAG_ORIGIN.with(|o| o.set(None));
    })
    .on_mouse_up_out(MouseButton::Left, |_, _, _| {
        WINDOW_DRAG_ORIGIN.with(|o| o.set(None));
    })
    .on_mouse_down_out(|_, _, _| {
        WINDOW_DRAG_ORIGIN.with(|o| o.set(None));
    })
}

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
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(8.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(text)
        .text_size(px(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(div().size(px(6.0)).rounded_full().bg(dot).flex_shrink_0())
        .child(label.into())
}

pub fn context_pill(name: &str, custom_color: Option<usize>, theme: &ThemePalette) -> Div {
    let idx = custom_color.unwrap_or_else(|| hash_context_index(name));
    let (bg, border, text) = theme.cluster_color(idx);
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .px(px(7.0))
        .py(px(1.5))
        .rounded(px(6.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(text)
        .text_size(px(12.0))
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
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(theme.bg_muted)
                .border_1()
                .border_color(theme.border_default)
                .text_color(theme.text_subtle)
                .text_size(px(10.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(k.to_string()),
        );
    }
    row
}

pub fn btn_primary(id: impl Into<SharedString>, label: impl Into<SharedString>, theme: &ThemePalette) -> Stateful<Div> {
    no_window_drag(
        div()
            .id(id.into())
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .h(px(32.0))
            .px(px(14.0))
            .rounded(px(6.0))
            .bg(theme.brand_600)
            .hover(|s| s.bg(theme.brand_700))
            .active(|s| s.bg(theme.brand_800))
            .border_1()
            .border_color(theme.brand_600)
            .text_color(theme.text_on_color)
            .text_size(px(13.5))
            .font_weight(gpui::FontWeight::MEDIUM)
            .cursor_pointer()
            .whitespace_nowrap()
            .child(label.into()),
    )
}

pub fn btn_outline(id: impl Into<SharedString>, label: impl Into<SharedString>, theme: &ThemePalette) -> Stateful<Div> {
    no_window_drag(
        div()
            .id(id.into())
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .h(px(32.0))
            .px(px(12.0))
            .rounded(px(6.0))
            .bg(theme.bg_card)
            .hover(|s| s.bg(theme.bg_muted))
            .border_1()
            .border_color(theme.border_default)
            .text_color(theme.text_default)
            .text_size(px(13.5))
            .font_weight(gpui::FontWeight::MEDIUM)
            .cursor_pointer()
            .whitespace_nowrap()
            .child(label.into()),
    )
}

pub fn btn_danger(id: impl Into<SharedString>, label: impl Into<SharedString>, theme: &ThemePalette) -> Stateful<Div> {
    no_window_drag(
        div()
            .id(id.into())
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .h(px(32.0))
            .px(px(14.0))
            .rounded(px(6.0))
            .bg(theme.danger_bg)
            .hover(|s| s.bg(theme.danger_bg_hover))
            .border_1()
            .border_color(theme.danger_bg)
            .text_color(theme.text_on_color)
            .text_size(px(13.5))
            .font_weight(gpui::FontWeight::MEDIUM)
            .cursor_pointer()
            .whitespace_nowrap()
            .child(label.into()),
    )
}

pub fn btn_ghost(id: impl Into<SharedString>, theme: &ThemePalette) -> Stateful<Div> {
    no_window_drag(
        div()
            .id(id.into())
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .hover(|s| s.bg(theme.bg_hover).text_color(theme.text_default))
            .active(|s| s.bg(theme.bg_pressed))
            .text_color(theme.text_muted)
            .text_size(px(13.0))
            .cursor_pointer()
            .whitespace_nowrap(),
    )
}

/// 1:1 Aptakube Refresh Metrics button (`x_`):
/// Ghost icon button (`size: xs, px-1`) composing Tabler `device-desktop-analytics` (20px)
/// with an overlapping bottom-right `reload` badge (11px) on a `bg_default` cutout.
pub fn btn_refresh_metrics(id: impl Into<SharedString>, theme: &ThemePalette) -> Stateful<Div> {
    btn_ghost(id, theme)
        .relative()
        .size(px(28.0))
        .p_0()
        .child(icon_svg("icons/device-desktop-analytics.svg", 19.0, theme.icon_muted))
        .child(
            div()
                .absolute()
                .bottom(px(2.0))
                .right(px(2.0))
                .size(px(12.0))
                .rounded_full()
                .bg(theme.bg_default)
                .flex()
                .items_center()
                .justify_center()
                .child(icon_svg("icons/reload.svg", 10.0, theme.icon_default)),
        )
}

/// 1:1 Aptakube Copy Permalink button (`QK`):
/// Compact ghost icon button with Tabler `link` icon (16px).
pub fn btn_copy_permalink(id: impl Into<SharedString>, theme: &ThemePalette) -> Stateful<Div> {
    btn_ghost(id, theme)
        .size(px(28.0))
        .p_0()
        .child(icon_svg("icons/link.svg", 16.0, theme.icon_muted))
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
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(theme.bg_muted)
        .border_1()
        .border_color(theme.border_default)
        .text_color(theme.text_muted)
        .text_size(px(12.0))
        .child(label.into())
        .into_any_element()
}
