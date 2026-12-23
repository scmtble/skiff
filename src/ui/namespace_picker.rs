use crate::theme::ThemePalette;
use crate::ui::components::{icon_svg, no_window_drag};
use crate::ui::text_input::{TextInput, TextInputEvent};
use gpui::{Context, Entity, Focusable, MouseButton, Subscription, deferred, div, prelude::*, px};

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
        let search_input = cx.new(|cx| TextInput::new("Search namespaces…", theme, cx));
        let sub = cx.subscribe(&search_input, |this, _, ev: &TextInputEvent, cx| {
            match ev {
                TextInputEvent::Changed(val) => {
                    this.search_query = val.clone();
                    cx.notify();
                }
                TextInputEvent::Escaped => {
                    this.open = false;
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
                    }
                    this.open = false;
                    this.search_query.clear();
                    this.search_input.update(cx, |i, cx| i.clear(cx));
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
            cx.notify();
        }
    }

    pub fn is_input_focused(&self, window: &gpui::Window, cx: &gpui::App) -> bool {
        self.open && self.search_input.read(cx).focus_handle(cx).is_focused(window)
    }

    fn toggle_ns(&mut self, ns: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self.selected.iter().position(|x| x == ns) {
            self.selected.remove(pos);
        } else {
            self.selected.push(ns.to_string());
        }
        cx.emit(NamespacePickerEvent::Changed(self.selected.clone()));
        cx.notify();
    }

    fn select_all_matching(&mut self, matching: &[String], cx: &mut Context<Self>) {
        for m in matching {
            if !self.selected.contains(m) {
                self.selected.push(m.clone());
            }
        }
        self.open = false;
        self.search_query.clear();
        self.search_input.update(cx, |i, cx| i.clear(cx));
        cx.emit(NamespacePickerEvent::Changed(self.selected.clone()));
        cx.notify();
    }

    fn clear_all(&mut self, cx: &mut Context<Self>) {
        self.selected.clear();
        self.open = false;
        self.search_query.clear();
        self.search_input.update(cx, |i, cx| i.clear(cx));
        cx.emit(NamespacePickerEvent::Changed(Vec::new()));
        cx.notify();
    }
}

impl Render for NamespacePicker {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let label = match self.selected.len() {
            0 => "All namespaces".to_string(),
            1 => self.selected[0].clone(),
            n => format!("{n} namespaces"),
        };
        let has_filter = !self.selected.is_empty();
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
                    .justify_between()
                    .gap(px(6.0))
                    .min_w(px(164.0))
                    .max_w(px(220.0))
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(4.0))
                    .bg(if has_filter { theme.brand_subtle } else { theme.bg_default })
                    .border_1()
                    .border_color(if self.open {
                        theme.border_focus
                    } else if has_filter {
                        theme.brand_800
                    } else {
                        theme.border_default
                    })
                    .hover(|s| s.border_color(theme.border_strong))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.open = !this.open;
                        if this.open {
                            this.search_input.update(cx, |i, cx| i.focus(window, cx));
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(if has_filter {
                                gpui::FontWeight::MEDIUM
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(if has_filter {
                                theme.brand_400
                            } else {
                                theme.text_subtle
                            })
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(label),
                    )
                    .child(icon_svg("icons/chevron-down.svg", 13.0, theme.icon_muted)),
            )
            .when(self.open, |el| {
                let mut list = div()
                    .w_full()
                    .flex()
                    .flex_col();

                // Top row: All namespaces OR Select all matching
                let top_label = if q.is_empty() {
                    "All namespaces"
                } else {
                    "Select all matching"
                };
                list = list.child(
                    div()
                        .id("ns-picker-top-opt")
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(10.0))
                        .py(px(6.0))
                        .border_b_1()
                        .border_color(theme.border_default)
                        .hover(|s| s.bg(theme.bg_hover))
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(if q.is_empty() && !has_filter {
                            theme.brand_400
                        } else {
                            theme.text_default
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.search_query.trim().is_empty() {
                                this.clear_all(cx);
                            } else {
                                this.select_all_matching(&matching_for_all, cx);
                            }
                        }))
                        .child(top_label)
                        .when(q.is_empty() && !has_filter, |e| {
                            e.child(icon_svg("icons/check.svg", 11.0, theme.brand_400))
                        }),
                );

                for (i, ns) in sorted.iter().enumerate() {
                    let is_sel = self.selected.contains(ns);
                    let ns_click = ns.clone();
                    let ns_chk = ns.clone();
                    list = list.child(
                        div()
                            .id(("ns-picker-opt", i))
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .px(px(10.0))
                            .py(px(5.0))
                            .hover(|s| s.bg(theme.bg_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                if crate::theme::is_primary_modifier(&event.modifiers()) || event.modifiers().shift {
                                    this.toggle_ns(&ns_click, cx);
                                } else {
                                    this.selected = vec![ns_click.clone()];
                                    this.open = false;
                                    this.search_query.clear();
                                    this.search_input.update(cx, |i, cx| i.clear(cx));
                                    cx.emit(NamespacePickerEvent::Changed(this.selected.clone()));
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .id(("ns-picker-chk", i))
                                    .size(px(13.0))
                                    .rounded(px(3.0))
                                    .border_1()
                                    .border_color(if is_sel {
                                        theme.brand_500
                                    } else {
                                        theme.border_strong
                                    })
                                    .bg(if is_sel {
                                        theme.brand_600
                                    } else {
                                        theme.transparent()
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
                                        e.child(icon_svg("icons/check.svg", 9.0, theme.text_on_color))
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(if is_sel {
                                        theme.text_strong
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

                el.child(
                    deferred(
                        div()
                            .id("ns-picker-popover")
                            .occlude()
                            .absolute()
                            .top(px(32.0))
                            .left_0()
                            .w(px(230.0))
                            .rounded(px(8.0))
                            .bg(theme.bg_elevated)
                            .border_1()
                            .border_color(theme.border_strong)
                            .shadow_lg()
                            .overflow_hidden()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .px(px(9.0))
                                    .h(px(32.0))
                                    .border_b_1()
                                    .border_color(theme.border_subtle)
                                    .child(icon_svg("icons/search.svg", 12.0, theme.icon_muted))
                                    .child(div().flex_1().min_w_0().child(self.search_input.clone())),
                            )
                            .child(
                                div()
                                    .id("ns-picker-list")
                                    .max_h(px(260.0))
                                    .overflow_y_scroll()
                                    .child(list),
                            ),
                    )
                    .with_priority(1),
                )
            })
    }
}
