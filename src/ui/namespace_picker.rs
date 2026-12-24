use crate::theme::ThemePalette;
use crate::ui::components::{icon_svg, no_window_drag};
use crate::ui::text_input::{TextInput, TextInputEvent};
use gpui::{Animation, AnimationExt, Context, Entity, Focusable, MouseButton, Subscription, deferred, div, ease_out_quint, prelude::*, px};
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum NamespacePickerEvent {
    Changed(Vec<String>),
}

impl gpui::EventEmitter<NamespacePickerEvent> for NamespacePicker {}

pub struct NamespacePicker {
    pub open: bool,
    selected: Vec<String>,
    available: Vec<String>,
    search_input: Entity<TextInput>,
    search_query: String,
    _sub: Subscription,
    pub theme: ThemePalette,
}

impl NamespacePicker {
    pub fn new(
        available: Vec<String>,
        selected: Vec<String>,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Self {
        let (init_label, init_bright) = Self::placeholder_for(&selected);
        let search_input = cx.new(|cx| {
            let mut ti = TextInput::new(init_label, theme, cx).with_text_size(14.0);
            ti.placeholder_bright = init_bright;
            ti
        });
        let sub = cx.subscribe(&search_input, |this, _, ev: &TextInputEvent, cx| {
            match ev {
                TextInputEvent::Changed(val) => {
                    let prev_empty = this.search_query.is_empty();
                    this.search_query = val.clone();
                    if !val.is_empty() || !prev_empty {
                        this.open = true;
                    }
                    cx.notify();
                }
                TextInputEvent::Escaped => {
                    if !this.search_query.is_empty() {
                        this.search_query.clear();
                        this.search_input.update(cx, |i, cx| i.set_value("", cx));
                    } else {
                        this.open = false;
                    }
                    cx.notify();
                }
                TextInputEvent::Submitted(_) => {
                    let q = this.search_query.trim().to_lowercase();
                    if q.is_empty() {
                        this.selected.clear();
                    } else if let Some(first) = this
                        .available
                        .iter()
                        .find(|ns| ns.to_lowercase().contains(&q))
                        .cloned()
                    {
                        this.selected = vec![first];
                    } else {
                        this.selected = vec![this.search_query.trim().to_string()];
                    }
                    this.open = false;
                    this.search_query.clear();
                    this.search_input.update(cx, |i, cx| i.set_value("", cx));
                    this.sync_placeholder(cx);
                    cx.emit(NamespacePickerEvent::Changed(this.selected.clone()));
                    cx.notify();
                }
            }
        });
        Self {
            open: false,
            selected,
            available,
            search_input,
            search_query: String::new(),
            _sub: sub,
            theme,
        }
    }

    fn placeholder_for(selected: &[String]) -> (String, bool) {
        match selected.len() {
            0 => ("All namespaces".to_string(), false),
            1 => (selected[0].clone(), true),
            n => (format!("{n} namespaces"), true),
        }
    }

    fn sync_placeholder(&self, cx: &mut Context<Self>) {
        let (label, bright) = Self::placeholder_for(&self.selected);
        self.search_input.update(cx, |i, cx| {
            i.set_placeholder(label, bright, cx);
        });
    }

    pub fn sync_theme(&mut self, theme: ThemePalette, cx: &mut Context<Self>) {
        self.theme = theme;
        self.search_input.update(cx, |i, cx| {
            i.theme = theme;
            cx.notify();
        });
    }

    pub fn set_available(&mut self, available: Vec<String>, cx: &mut Context<Self>) {
        if self.available != available {
            self.available = available;
            cx.notify();
        }
    }

    pub fn set_selected(&mut self, selected: Vec<String>, cx: &mut Context<Self>) {
        if self.selected != selected {
            self.selected = selected;
            self.sync_placeholder(cx);
            cx.notify();
        }
    }

    pub fn is_input_focused(&self, window: &gpui::Window, cx: &gpui::App) -> bool {
        self.search_input.read(cx).focus_handle(cx).is_focused(window)
    }

    fn toggle_ns(&mut self, ns: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self.selected.iter().position(|x| x == ns) {
            self.selected.remove(pos);
        } else {
            self.selected.push(ns.to_string());
        }
        self.sync_placeholder(cx);
        cx.emit(NamespacePickerEvent::Changed(self.selected.clone()));
        cx.notify();
    }

    fn select_all_matching(&mut self, matching: &[String], window: &mut gpui::Window, cx: &mut Context<Self>) {
        for m in matching {
            if !self.selected.contains(m) {
                self.selected.push(m.clone());
            }
        }
        self.open = false;
        self.search_query.clear();
        self.search_input.update(cx, |i, cx| i.set_value("", cx));
        self.sync_placeholder(cx);
        window.blur(cx);
        cx.emit(NamespacePickerEvent::Changed(self.selected.clone()));
        cx.notify();
    }

    fn clear_all(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.selected.clear();
        self.open = false;
        self.search_query.clear();
        self.search_input.update(cx, |i, cx| i.set_value("", cx));
        self.sync_placeholder(cx);
        window.blur(cx);
        cx.emit(NamespacePickerEvent::Changed(Vec::new()));
        cx.notify();
    }
}

impl Render for NamespacePicker {
    fn render(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let has_filter = !self.selected.is_empty();
        let is_focused = self.open || self.search_input.read(cx).focus_handle(cx).is_focused(window);
        let q = self.search_query.trim().to_lowercase();
        let mut sorted: Vec<String> = self
            .available
            .iter()
            .filter(|ns| q.is_empty() || ns.to_lowercase().contains(&q))
            .cloned()
            .collect();
        // Selected items pinned to top
        sorted.sort_by(|a, b| {
            let sa = self.selected.contains(a);
            let sb = self.selected.contains(b);
            sb.cmp(&sa).then_with(|| a.cmp(b))
        });

        let matching_for_all = sorted.clone();

        no_window_drag(div().relative().flex_shrink_0())
            .child(
                div()
                    .id("ns-picker-btn")
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .w(px(164.0))
                    .h(px(32.0))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .bg(theme.bg_default)
                    .when(is_focused, |el| el.border_2().border_color(theme.border_focus))
                    .when(!is_focused, |el| {
                        el.border_1()
                            .border_color(theme.border_default)
                            .hover(|s| s.border_color(theme.border_strong))
                    })
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                        this.open = true;
                        this.search_input.update(cx, |i, cx| i.focus(window, cx));
                        cx.notify();
                    }))
                    .on_click(|_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(div().flex_1().min_w_0().child(self.search_input.clone()))
                    .when(has_filter || !self.search_query.is_empty(), |el| {
                        el.child(
                            div()
                                .id("ns-picker-clear")
                                .size(px(22.0))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(theme.bg_muted))
                                .cursor_pointer()
                                .flex_shrink_0()
                                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.clear_all(window, cx);
                                }))
                                .child(icon_svg("icons/x.svg", 13.0, theme.icon_muted)),
                        )
                    }),
            )
            .when(self.open, |el| {
                let mut rows = div()
                    .w_full()
                    .p(px(4.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0));

                if sorted.is_empty() && !q.is_empty() {
                    rows = rows.child(
                        div()
                            .p(px(10.0))
                            .text_size(px(12.5))
                            .text_color(theme.text_subtle)
                            .child(format!("No namespaces match \"{}\". Press Enter to select.", self.search_query.trim())),
                    );
                } else {
                    for (i, ns) in sorted.iter().enumerate() {
                        let is_sel = self.selected.contains(ns);
                        let ns_click = ns.clone();
                        let ns_chk = ns.clone();
                        rows = rows.child(
                            div()
                                .id(("ns-picker-opt", i))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(4.0))
                                .hover(|s| s.bg(theme.bg_muted))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    if crate::theme::is_primary_modifier(&event.modifiers()) || event.modifiers().shift {
                                        this.toggle_ns(&ns_click, cx);
                                    } else {
                                        this.selected = vec![ns_click.clone()];
                                        this.open = false;
                                        this.search_query.clear();
                                        this.search_input.update(cx, |i, cx| i.set_value("", cx));
                                        this.sync_placeholder(cx);
                                        window.blur(cx);
                                        cx.emit(NamespacePickerEvent::Changed(this.selected.clone()));
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    div()
                                        .id(("ns-picker-chk", i))
                                        .size(px(15.0))
                                        .rounded(px(3.5))
                                        .border_1()
                                        .border_color(if is_sel {
                                            theme.brand_500
                                        } else {
                                            theme.border_strong
                                        })
                                        .bg(if is_sel {
                                            theme.brand_600
                                        } else {
                                            theme.bg_card
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .flex_shrink_0()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.toggle_ns(&ns_chk, cx);
                                        }))
                                        .when(is_sel, |e| {
                                            e.child(icon_svg("icons/check.svg", 10.5, theme.text_on_color))
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .text_color(if is_sel {
                                            theme.text_default
                                        } else {
                                            theme.text_muted
                                        })
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(ns.clone()),
                                ),
                        );
                    }
                }

                // Top row: All namespaces OR Select all matching (Aptakube: border-b border-default, text-base 14px)
                let top_label = if q.is_empty() {
                    "All namespaces"
                } else {
                    "Select all matching"
                };

                el.child(
                    deferred(
                        div()
                            .id("ns-picker-popover")
                            .occlude()
                            .absolute()
                            .top(px(36.0))
                            .left_0()
                            .w(px(256.0))
                            .rounded(px(4.0))
                            .bg(theme.bg_default)
                            .border_1()
                            .border_color(theme.border_default)
                            .shadow_lg()
                            .overflow_hidden()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .id("ns-picker-top-opt")
                                    .flex()
                                    .items_center()
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .border_b_1()
                                    .border_color(theme.border_default)
                                    .hover(|s| s.bg(theme.bg_muted))
                                    .cursor_pointer()
                                    .text_size(px(14.0))
                                    .text_color(if q.is_empty() && !has_filter {
                                        theme.text_default
                                    } else {
                                        theme.text_muted
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        if this.search_query.trim().is_empty() {
                                            this.clear_all(window, cx);
                                        } else {
                                            this.select_all_matching(&matching_for_all, window, cx);
                                        }
                                    }))
                                    .child(top_label),
                            )
                            .child(
                                div()
                                    .id("ns-picker-list")
                                    .max_h(px(240.0))
                                    .overflow_y_scroll()
                                    .child(rows),
                            )
                            .with_animation(
                                "ns-picker-pop-in",
                                Animation::new(Duration::from_millis(130)).with_easing(ease_out_quint()),
                                |el, t| el.opacity(t).mt(px((1.0 - t) * -4.0)),
                            ),
                    )
                    .with_priority(1),
                )
            })
    }
}
