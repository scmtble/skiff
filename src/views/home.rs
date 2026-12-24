use crate::k8s::contexts::KubeContextInfo;
use crate::preferences::{Preferences, ViewMode, Workspace};
use crate::theme::ThemePalette;
use crate::ui::components::{
    btn_ghost, btn_outline, btn_primary, context_pill, empty_state, icon_svg, key_hint,
    window_header_bar,
};
use crate::ui::text_input::{TextInput, TextInputEvent};
use gpui::{Animation, AnimationExt, Context, Entity, Focusable, MouseButton, Subscription, deferred, div, ease_out_quint, prelude::*, px};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

pub enum HomeAction {
    OpenContexts(Vec<String>),
    OpenTerminal(Vec<String>),
    RefreshContexts,
    CycleTheme,
    OpenSettings,
    OpenShortcuts,
    SetViewMode(ViewMode),
    SetGridColumns(usize),
    SetGroupsExpanded { workspaces: bool, contexts: bool },
    NewWorkspace(Vec<String>),
    EditWorkspace(Workspace),
    DuplicateWorkspace(Workspace),
    DeleteWorkspace(String),
    EditContext(String),
    ToggleLock(String),
    RevealKubeconfig(PathBuf),
}

#[derive(Debug, Clone)]
enum HomeContextMenu {
    Context { name: String, source_file: PathBuf, x: f32, y: f32 },
    Workspace { ws: Workspace, x: f32, y: f32 },
}

pub struct HomeView {
    pub search_input: Entity<TextInput>,
    search_query: String,
    active_tag: Option<String>,
    selected_contexts: HashSet<String>,
    workspaces_expanded: bool,
    contexts_expanded: bool,
    view_menu_open: bool,
    ctx_menu: Option<HomeContextMenu>,
    _sub: Subscription,
}

impl HomeView {
    pub fn new(theme: ThemePalette, prefs: &Preferences, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| TextInput::new("Search by name, cluster or tag", theme, cx).with_text_size(14.0));
        let sub = cx.subscribe(&search_input, |this, _, event: &TextInputEvent, cx| match event {
            TextInputEvent::Changed(val) => {
                this.search_query = val.clone();
                cx.notify();
            }
            TextInputEvent::Escaped => {
                this.view_menu_open = false;
                this.ctx_menu = None;
                cx.notify();
            }
            TextInputEvent::Submitted(_) => {}
        });
        Self {
            search_input,
            search_query: String::new(),
            active_tag: None,
            selected_contexts: HashSet::new(),
            workspaces_expanded: prefs.home_workspaces_expanded,
            contexts_expanded: prefs.home_contexts_expanded,
            view_menu_open: false,
            ctx_menu: None,
            _sub: sub,
        }
    }

    pub fn focus_search(&self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |i, cx| i.focus(window, cx));
    }

    pub fn is_search_focused(&self, window: &gpui::Window, cx: &gpui::App) -> bool {
        self.search_input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if !self.selected_contexts.is_empty() || self.view_menu_open || self.ctx_menu.is_some() {
            self.selected_contexts.clear();
            self.view_menu_open = false;
            self.ctx_menu = None;
            cx.notify();
        }
    }

    pub fn take_selected_contexts(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let mut v: Vec<String> = self.selected_contexts.drain().collect();
        v.sort();
        if !v.is_empty() {
            cx.notify();
        }
        v
    }

    pub fn toggle_select_all(&mut self, all_names: &[String], cx: &mut Context<Self>) {
        if self.selected_contexts.len() == all_names.len() && !all_names.is_empty() {
            self.selected_contexts.clear();
        } else {
            self.selected_contexts = all_names.iter().cloned().collect();
        }
        cx.notify();
    }

    pub fn sync_theme(&mut self, theme: ThemePalette, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| {
            input.theme = theme;
            cx.notify();
        });
    }

    pub fn render_home(
        &mut self,
        contexts: &[KubeContextInfo],
        duplicate_contexts: &[String],
        prefs: &Preferences,
        theme: &ThemePalette,
        window: &gpui::Window,
        on_action: impl Fn(HomeAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let query = self.search_query.trim().to_lowercase();
        let active_tag = self.active_tag.clone();

        let all_tags = prefs.all_tags();
        let filtered_contexts: Vec<&KubeContextInfo> = contexts
            .iter()
            .filter(|c| {
                let c_pref = prefs.contexts.get(&c.name);
                if let Some(ref tag) = active_tag {
                    let has_tag = c_pref.map(|p| p.tags.iter().any(|t| t == tag)).unwrap_or(false);
                    if !has_tag {
                        return false;
                    }
                }
                if query.is_empty() {
                    return true;
                }
                c.name.to_lowercase().contains(&query)
                    || c.cluster.to_lowercase().contains(&query)
                    || c.server_host.to_lowercase().contains(&query)
                    || c_pref
                        .and_then(|p| p.alias.as_deref())
                        .map(|a| a.to_lowercase().contains(&query))
                        .unwrap_or(false)
                    || c_pref
                        .map(|p| p.tags.iter().any(|t| t.to_lowercase().contains(&query)))
                        .unwrap_or(false)
            })
            .collect();

        let filtered_workspaces: Vec<&Workspace> = prefs
            .workspaces
            .iter()
            .filter(|w| {
                if query.is_empty() {
                    true
                } else {
                    w.name.to_lowercase().contains(&query)
                        || w.contexts.iter().any(|c| c.to_lowercase().contains(&query))
                }
            })
            .collect();

        let theme_icon = if theme.is_dark { "icons/moon.svg" } else { "icons/sun.svg" };
        let on_theme = on_action.clone();
        let on_shortcuts = on_action.clone();
        let on_settings = on_action.clone();
        let oa_vm_grid = on_action.clone();
        let oa_vm_list = on_action.clone();
        let oa_ref = on_action.clone();

        // Fixed top-right utility controls (Aptakube: fixed top-6 right-6 flex items-center gap-2)
        let top_right = div()
            .absolute()
            .top(px(20.0))
            .right(px(24.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                btn_ghost("home-theme-btn", theme)
                    .h(px(32.0))
                    .rounded(px(10.0))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        on_theme(HomeAction::CycleTheme, window, cx);
                    }))
                    .child(icon_svg(theme_icon, 15.0, theme.icon_default))
                    .child(prefs.theme.label()),
            )
            .child(
                btn_ghost("home-shortcuts-btn", theme)
                    .size(px(32.0))
                    .p_0()
                    .rounded(px(10.0))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        on_shortcuts(HomeAction::OpenShortcuts, window, cx);
                    }))
                    .child(icon_svg("icons/keyboard.svg", 16.0, theme.icon_default)),
            )
            .child(
                btn_ghost("home-settings-btn", theme)
                    .h(px(32.0))
                    .rounded(px(10.0))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        on_settings(HomeAction::OpenSettings, window, cx);
                    }))
                    .child(icon_svg("icons/settings.svg", 15.0, theme.icon_default))
                    .child("Settings"),
            );

        // Centered logo + Search box (w-80) + View settings popover button (cO)
        let cols = prefs.grid_columns.clamp(2, 4);
        let is_list = prefs.view_mode == ViewMode::List;
        let container_max_w = if is_list {
            680.0
        } else {
            match cols {
                2 => 720.0,
                4 => 1360.0,
                _ => 1040.0,
            }
        };
        let card_w = if is_list {
            680.0
        } else {
            match cols {
                2 => 352.0,
                4 => 332.0,
                _ => 338.0,
            }
        };

        let view_settings_btn = div()
            .relative()
            .child(
                div()
                    .id("home-view-settings-btn")
                    .size(px(36.0))
                    .rounded(px(12.0))
                    .bg(theme.bg_card)
                    .border_1()
                    .border_color(if self.view_menu_open {
                        theme.border_strong
                    } else {
                        theme.border_default
                    })
                    .hover(|s| s.border_color(theme.border_strong))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.view_menu_open = !this.view_menu_open;
                        this.ctx_menu = None;
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(icon_svg("icons/sliders.svg", 16.0, theme.icon_default)),
            )
            .when(self.view_menu_open, |el| {
                el.child(
                    deferred(
                        div()
                            .id("home-view-popover")
                            .occlude()
                            .absolute()
                            .top(px(40.0))
                            .right_0()
                            .w(px(270.0))
                            .rounded(px(14.0))
                            .bg(theme.bg_elevated)
                            .border_1()
                            .border_color(theme.border_default)
                            .shadow_lg()
                            .overflow_hidden()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                        // View mode row
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(14.0))
                                .py(px(10.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(12.5))
                                        .child(div().text_color(theme.text_subtle).child("View:"))
                                        .child(
                                            div()
                                                .text_color(theme.text_default)
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .child(if is_list { "List" } else { "Grid" }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .p(px(2.0))
                                        .rounded(px(6.0))
                                        .bg(theme.bg_muted)
                                        .border_1()
                                        .border_color(theme.border_default)
                                        .child(
                                            div()
                                                .id("vm-grid")
                                                .p(px(4.0))
                                                .rounded(px(4.0))
                                                .bg(if !is_list { theme.bg_card } else { theme.transparent() })
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |_, _, w, cx| {
                                                    oa_vm_grid(HomeAction::SetViewMode(ViewMode::Grid), w, cx);
                                                }))
                                                .child(icon_svg("icons/grid.svg", 13.0, if !is_list { theme.text_strong } else { theme.icon_muted })),
                                        )
                                        .child(
                                            div()
                                                .id("vm-list")
                                                .p(px(4.0))
                                                .rounded(px(4.0))
                                                .bg(if is_list { theme.bg_card } else { theme.transparent() })
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |_, _, w, cx| {
                                                    oa_vm_list(HomeAction::SetViewMode(ViewMode::List), w, cx);
                                                }))
                                                .child(icon_svg("icons/list.svg", 13.0, if is_list { theme.text_strong } else { theme.icon_muted })),
                                        ),
                                ),
                        )
                        // Columns row
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(14.0))
                                .py(px(10.0))
                                .border_t_1()
                                .border_color(theme.border_subtle)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(12.5))
                                        .child(div().text_color(if is_list { theme.text_placeholder } else { theme.text_subtle }).child("Columns:"))
                                        .child(div().text_color(if is_list { theme.text_placeholder } else { theme.text_default }).child(format!("{cols}"))),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .p(px(2.0))
                                        .rounded(px(6.0))
                                        .bg(theme.bg_muted)
                                        .border_1()
                                        .border_color(theme.border_default)
                                        .children([2usize, 3, 4].into_iter().map(|n| {
                                            let oa_c = on_action.clone();
                                            let active = !is_list && cols == n;
                                            div()
                                                .id(gpui::SharedString::from(format!("vm-col-{n}")))
                                                .px(px(8.0))
                                                .py(px(2.0))
                                                .rounded(px(4.0))
                                                .bg(if active { theme.bg_card } else { theme.transparent() })
                                                .text_size(px(11.5))
                                                .text_color(if is_list {
                                                    theme.text_placeholder
                                                } else if active {
                                                    theme.text_strong
                                                } else {
                                                    theme.text_subtle
                                                })
                                                .when(!is_list, |d| d.cursor_pointer())
                                                .on_click(cx.listener(move |_, _, w, cx| {
                                                    if !is_list {
                                                        oa_c(HomeAction::SetGridColumns(n), w, cx);
                                                    }
                                                }))
                                                .child(n.to_string())
                                        })),
                                ),
                        )
                        // Refresh contexts action
                        .child(
                            div()
                                .id("vm-refresh-ctx")
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(14.0))
                                .py(px(11.0))
                                .border_t_1()
                                .border_color(theme.border_subtle)
                                .hover(|s| s.bg(theme.bg_hover))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.view_menu_open = false;
                                    oa_ref(HomeAction::RefreshContexts, w, cx);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(theme.text_default)
                                        .child("Refresh contexts"),
                                )
                                .child(key_hint(&[crate::theme::PRIMARY_KEY_LABEL, "R"], theme)),
                        ),
                    )
                    .with_priority(1),
                )
            });

        let header = div()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(56.0))
            .pb(px(28.0))
            .child(icon_svg("icons/skiff.svg", 64.0, theme.brand_500))
            .child(
                div()
                    .mt(px(36.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .w(px(320.0))
                            .h(px(36.0))
                            .px(px(12.0))
                            .rounded(px(12.0))
                            .bg(theme.bg_card)
                            .border_1()
                            .border_color(theme.border_default)
                            .child(icon_svg("icons/search.svg", 15.0, theme.icon_muted))
                            .child(div().flex_1().min_w_0().child(self.search_input.clone()))
                            .when(!self.search_query.is_empty(), |el| {
                                el.child(
                                    div()
                                        .id("home-search-clear")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.search_input.update(cx, |inp, cx| inp.clear(cx));
                                            this.search_query.clear();
                                            cx.notify();
                                        }))
                                        .child(icon_svg("icons/x.svg", 12.0, theme.icon_muted)),
                                )
                            })
                            .when(self.search_query.is_empty(), |el| {
                                el.child(key_hint(&[crate::theme::PRIMARY_KEY_LABEL, "F"], theme))
                            }),
                    )
                    .child(view_settings_btn),
            )
            .when(!all_tags.is_empty(), |el| {
                let mut row = div().mt(px(12.0)).flex().flex_wrap().justify_center().gap(px(6.0));
                for tag in &all_tags {
                    let t_clone = tag.clone();
                    let is_active = self.active_tag.as_deref() == Some(tag.as_str());
                    row = row.child(
                        div()
                            .id(gpui::SharedString::from(format!("tag-{tag}")))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .px(px(8.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(if is_active { theme.brand_500 } else { theme.border_default })
                            .bg(if is_active { theme.brand_subtle } else { theme.transparent() })
                            .text_color(if is_active { theme.text_default } else { theme.text_subtle })
                            .text_size(px(12.0))
                            .cursor_pointer()
                            .hover(|s| s.border_color(theme.border_strong).text_color(theme.text_default))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.active_tag.as_deref() == Some(t_clone.as_str()) {
                                    this.active_tag = None;
                                } else {
                                    this.active_tag = Some(t_clone.clone());
                                }
                                cx.notify();
                            }))
                            .child(format!("#{tag}")),
                    );
                }
                el.child(row)
            });

        // Workspaces section (filled rounded-3xl cards)
        let on_new_ws = on_action.clone();
        let ws_section = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .w_full()
            .max_w(px(container_max_w))
            .when(!filtered_workspaces.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .id("ws-toggle")
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .cursor_pointer()
                                .on_click({
                                    let oa_grp = on_action.clone();
                                    cx.listener(move |this, _, w, cx| {
                                        this.workspaces_expanded = !this.workspaces_expanded;
                                        oa_grp(
                                            HomeAction::SetGroupsExpanded {
                                                workspaces: this.workspaces_expanded,
                                                contexts: this.contexts_expanded,
                                            },
                                            w,
                                            cx,
                                        );
                                        cx.notify();
                                    })
                                })
                                .child(icon_svg(
                                    if self.workspaces_expanded { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" },
                                    13.0,
                                    theme.icon_muted,
                                ))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme.text_muted)
                                        .child("Workspaces"),
                                ),
                        )
                        .child(
                            btn_ghost("home-new-ws", theme)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let ctxs: Vec<String> = this.selected_contexts.iter().cloned().collect();
                                    on_new_ws(HomeAction::NewWorkspace(ctxs), window, cx);
                                }))
                                .child(icon_svg("icons/plus.svg", 12.0, theme.icon_muted))
                                .child("New Workspace"),
                        ),
                )
            })
            .when(self.workspaces_expanded && !filtered_workspaces.is_empty(), |el| {
                let mut grid = div().flex().flex_wrap().gap(px(8.0)).pb(px(32.0));
                for ws in &filtered_workspaces {
                    let ws_clone = (*ws).clone();
                    let ws_open = ws_clone.contexts.clone();
                    let ws_ctx_menu = ws_clone.clone();
                    let oa_open = on_action.clone();
                    let ws_id = ws.id.clone();

                    grid = grid.child(
                        div()
                            .id(gpui::SharedString::from(format!("ws-card-{ws_id}")))
                            .w(px(card_w))
                            .p(px(18.0))
                            .rounded(px(20.0))
                            .bg(theme.bg_card)
                            .border_1()
                            .border_color(theme.transparent())
                            .hover(|s| s.bg(theme.bg_muted))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                                this.view_menu_open = false;
                                this.ctx_menu = None;
                                if ev.click_count() >= 2 {
                                    oa_open(HomeAction::OpenContexts(ws_open.clone()), window, cx);
                                } else {
                                    // Select workspace contexts on single-click
                                    let all_sel = ws_open.iter().all(|c| this.selected_contexts.contains(c));
                                    if all_sel {
                                        for c in &ws_open {
                                            this.selected_contexts.remove(c);
                                        }
                                    } else {
                                        for c in &ws_open {
                                            this.selected_contexts.insert(c.clone());
                                        }
                                    }
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                this.ctx_menu = Some(HomeContextMenu::Workspace {
                                    ws: ws_ctx_menu.clone(),
                                    x: f32::from(ev.position.x),
                                    y: f32::from(ev.position.y),
                                });
                                cx.notify();
                            }))
                            .flex()
                            .items_center()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .size(px(42.0))
                                    .rounded_full()
                                    .bg(theme.brand_subtle)
                                    .border_1()
                                    .border_color(theme.brand_800)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(icon_svg("icons/layers.svg", 18.0, theme.brand_400)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .text_size(px(14.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme.text_default)
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(ws.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(theme.text_subtle)
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(ws.contexts.join(", ")),
                                    ),
                            ),
                    );
                }
                el.child(grid)
            });

        // Contexts Section (rounded-3xl cards, single-click selects, double-click opens, right-click menu)
        let mut ctx_section = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .w_full()
            .max_w(px(container_max_w))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("ctx-toggle")
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .on_click({
                                let oa_grp = on_action.clone();
                                cx.listener(move |this, _, w, cx| {
                                    this.contexts_expanded = !this.contexts_expanded;
                                    oa_grp(
                                        HomeAction::SetGroupsExpanded {
                                            workspaces: this.workspaces_expanded,
                                            contexts: this.contexts_expanded,
                                        },
                                        w,
                                        cx,
                                    );
                                    cx.notify();
                                })
                            })
                            .child(icon_svg(
                                if self.contexts_expanded { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" },
                                13.0,
                                theme.icon_muted,
                            ))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text_muted)
                                    .child("Contexts"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_placeholder)
                            .child("Click to select · Double-click to open"),
                    ),
            );

        if self.contexts_expanded {
            if filtered_contexts.is_empty() {
                ctx_section = ctx_section.child(empty_state(
                    "icons/kubernetes.svg",
                    if contexts.is_empty() { "No kubeconfig contexts found" } else { "No matching contexts" },
                    if contexts.is_empty() {
                        "Add a kubeconfig file to ~/.kube/config or set KUBECONFIG"
                    } else {
                        "Try a different name, cluster, tag or workspace."
                    },
                    theme,
                ));
            } else {
                let mut grid = div().flex().flex_wrap().gap(px(6.0));
                for ctx_info in filtered_contexts {
                    let name = ctx_info.name.clone();
                    let name_click = name.clone();
                    let name_rclick = name.clone();
                    let source_file_rclick = ctx_info.source_file.clone();
                    let is_selected = self.selected_contexts.contains(&name);
                    let c_pref = prefs.contexts.get(&name);
                    let is_locked = c_pref.map(|p| p.locked).unwrap_or(false);
                    let alias = c_pref.and_then(|p| p.alias.as_deref());
                    let display_title = ctx_info.display_title(alias);
                    let display_subtitle = ctx_info.display_subtitle(alias);
                    let tags: Vec<String> = c_pref.map(|p| p.tags.clone()).unwrap_or_default();
                    let custom_color = c_pref.and_then(|p| p.color);
                    let (icon_bg, icon_border, icon_fg) = if let Some(ci) = custom_color {
                        theme.cluster_color(ci)
                    } else {
                        let p_col = theme.provider_color(ctx_info.provider);
                        (theme.bg_muted, theme.border_subtle, p_col)
                    };
                    let oa_open = on_action.clone();

                    grid = grid.child(
                        div()
                            .id(gpui::SharedString::from(format!("ctx-card-{name}")))
                            .w(px(card_w))
                            .p(px(14.0))
                            .rounded(px(20.0))
                            .bg(if is_selected { theme.bg_selected } else { theme.bg_default })
                            .border_1()
                            .border_color(if is_selected { theme.brand_500 } else { theme.border_card })
                            .hover(|s| {
                                if is_selected {
                                    s.border_color(theme.brand_500)
                                } else {
                                    s.border_color(theme.border_strong)
                                }
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                                this.view_menu_open = false;
                                this.ctx_menu = None;
                                if ev.click_count() >= 2 {
                                    if !this.selected_contexts.contains(&name_click) {
                                        this.selected_contexts.insert(name_click.clone());
                                    }
                                    let target = if this.selected_contexts.len() > 1
                                        && this.selected_contexts.contains(&name_click)
                                    {
                                        let mut v: Vec<String> = this.selected_contexts.iter().cloned().collect();
                                        v.sort();
                                        v
                                    } else {
                                        vec![name_click.clone()]
                                    };
                                    this.selected_contexts.clear();
                                    oa_open(HomeAction::OpenContexts(target), window, cx);
                                } else if crate::theme::is_primary_modifier(&ev.modifiers()) || ev.modifiers().shift {
                                    if !this.selected_contexts.remove(&name_click) {
                                        this.selected_contexts.insert(name_click.clone());
                                    }
                                    cx.notify();
                                } else {
                                    // Single-click selects this context (or toggles off if already the sole selection)
                                    if this.selected_contexts.len() == 1
                                        && this.selected_contexts.contains(&name_click)
                                    {
                                        this.selected_contexts.clear();
                                    } else {
                                        this.selected_contexts.clear();
                                        this.selected_contexts.insert(name_click.clone());
                                    }
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                this.ctx_menu = Some(HomeContextMenu::Context {
                                    name: name_rclick.clone(),
                                    source_file: source_file_rclick.clone(),
                                    x: f32::from(ev.position.x),
                                    y: f32::from(ev.position.y),
                                });
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .size(px(44.0))
                                    .rounded_full()
                                    .bg(icon_bg)
                                    .border_1()
                                    .border_color(icon_border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(icon_svg(ctx_info.provider.icon_path(), 22.0, icon_fg)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .flex_1()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .text_size(px(14.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(theme.text_default)
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .whitespace_nowrap()
                                                    .child(display_title),
                                            )
                                            .when(is_locked, |el| {
                                                el.child(icon_svg("icons/lock.svg", 12.0, theme.warning_icon))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(theme.text_subtle)
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .child(display_subtitle),
                                    )
                                    .when(!tags.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap(px(4.0))
                                                .mt(px(2.0))
                                                .children(tags.into_iter().take(4).map(|t| {
                                                    div()
                                                        .px(px(5.0))
                                                        .py(px(0.5))
                                                        .rounded(px(4.0))
                                                        .bg(theme.bg_muted)
                                                        .text_size(px(10.0))
                                                        .text_color(theme.text_subtle)
                                                        .child(format!("#{t}"))
                                                })),
                                        )
                                    }),
                            )
                            .when(is_selected, |el| {
                                el.child(
                                    div()
                                        .size(px(20.0))
                                        .rounded_full()
                                        .bg(theme.brand_600)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .flex_shrink_0()
                                        .child(icon_svg("icons/check.svg", 12.0, theme.text_on_color)),
                                )
                            }),
                    );
                }
                ctx_section = ctx_section.child(grid);
            }
        }

        // Right-click context menu overlay
        let vp = window.viewport_size();
        let max_menu_x = (f32::from(vp.width) - 222.0).max(8.0);
        let max_menu_y = (f32::from(vp.height) - 180.0).max(8.0);
        let ctx_menu_el = self.ctx_menu.clone().map(|menu| {
            let mut pop = div()
                .id("home-ctx-menu")
                .absolute()
                .left(px(match &menu {
                    HomeContextMenu::Context { x, .. } | HomeContextMenu::Workspace { x, .. } => x.clamp(8.0, max_menu_x),
                }))
                .top(px(match &menu {
                    HomeContextMenu::Context { y, .. } | HomeContextMenu::Workspace { y, .. } => y.clamp(8.0, max_menu_y),
                }))
                .w(px(210.0))
                .p(px(4.0))
                .rounded(px(10.0))
                .bg(theme.bg_elevated)
                .border_1()
                .border_color(theme.border_strong)
                .shadow_lg()
                .flex()
                .flex_col()
                .on_click(|_, _, cx| cx.stop_propagation());

            match menu {
                HomeContextMenu::Context { name, source_file, .. } => {
                    let is_locked = prefs.is_context_locked(&name);
                    let (n1, n2, n3, n4, n5) = (name.clone(), name.clone(), name.clone(), name.clone(), name);
                    let (oa1, oa2, oa3, oa4, oa5, oa6) = (
                        on_action.clone(),
                        on_action.clone(),
                        on_action.clone(),
                        on_action.clone(),
                        on_action.clone(),
                        on_action.clone(),
                    );
                    let reveal_label = if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in Folder" };
                    pop = pop
                        .child(menu_row("hm-open", "icons/external-link.svg", "Open", false, theme, cx.listener(move |this, _, w, cx| {
                            this.ctx_menu = None;
                            oa1(HomeAction::OpenContexts(vec![n1.clone()]), w, cx);
                        })))
                        .child(menu_row("hm-term", "icons/terminal.svg", "Open in Terminal", false, theme, cx.listener(move |this, _, w, cx| {
                            this.ctx_menu = None;
                            oa2(HomeAction::OpenTerminal(vec![n2.clone()]), w, cx);
                        })))
                        .child(div().h(px(1.0)).my(px(3.0)).bg(theme.border_subtle))
                        .child(menu_row("hm-edit", "icons/edit.svg", "Edit Context…", false, theme, cx.listener(move |this, _, w, cx| {
                            this.ctx_menu = None;
                            oa5(HomeAction::EditContext(n5.clone()), w, cx);
                        })))
                        .child(menu_row(
                            "hm-lock",
                            if is_locked { "icons/unlock.svg" } else { "icons/lock.svg" },
                            if is_locked { "Unlock Protection" } else { "Protect Context" },
                            false,
                            theme,
                            cx.listener(move |this, _, w, cx| {
                                this.ctx_menu = None;
                                oa3(HomeAction::ToggleLock(n3.clone()), w, cx);
                            }),
                        ))
                        .child(menu_row("hm-ws", "icons/layers.svg", "Save as Workspace", false, theme, cx.listener(move |this, _, w, cx| {
                            this.ctx_menu = None;
                            oa4(HomeAction::NewWorkspace(vec![n4.clone()]), w, cx);
                        })))
                        .child(div().h(px(1.0)).my(px(3.0)).bg(theme.border_subtle))
                        .child(menu_row("hm-reveal", "icons/folder.svg", reveal_label, false, theme, cx.listener(move |this, _, w, cx| {
                            this.ctx_menu = None;
                            oa6(HomeAction::RevealKubeconfig(source_file.clone()), w, cx);
                        })));
                }
                HomeContextMenu::Workspace { ws, .. } => {
                    let ws_open = ws.contexts.clone();
                    let ws_term = ws.contexts.clone();
                    let ws_edit = ws.clone();
                    let ws_dup = ws.clone();
                    let ws_del = ws.id.clone();
                    let (oa1, oa2, oa3, oa4, oa5) = (
                        on_action.clone(),
                        on_action.clone(),
                        on_action.clone(),
                        on_action.clone(),
                        on_action.clone(),
                    );
                    pop = pop
                        .child(menu_row("hw-open", "icons/external-link.svg", "Open", false, theme, cx.listener(move |this, _, w, cx| {
                            this.ctx_menu = None;
                            oa1(HomeAction::OpenContexts(ws_open.clone()), w, cx);
                        })))
                        .child(menu_row("hw-term", "icons/terminal.svg", "Open in Terminal", false, theme, cx.listener(move |this, _, w, cx| {
                            this.ctx_menu = None;
                            oa2(HomeAction::OpenTerminal(ws_term.clone()), w, cx);
                        })))
                        .child(div().h(px(1.0)).my(px(3.0)).bg(theme.border_subtle))
                        .child(menu_row("hw-edit", "icons/edit.svg", "Edit Workspace", false, theme, cx.listener(move |this, _, w, cx| {
                            this.ctx_menu = None;
                            oa3(HomeAction::EditWorkspace(ws_edit.clone()), w, cx);
                        })))
                        .child(menu_row("hw-dup", "icons/copy.svg", "Duplicate", false, theme, cx.listener(move |this, _, w, cx| {
                            this.ctx_menu = None;
                            oa5(HomeAction::DuplicateWorkspace(ws_dup.clone()), w, cx);
                        })))
                        .child(div().h(px(1.0)).my(px(3.0)).bg(theme.border_subtle))
                        .child(menu_row("hw-del", "icons/trash.svg", "Delete Workspace", true, theme, cx.listener(move |this, _, w, cx| {
                            this.ctx_menu = None;
                            oa4(HomeAction::DeleteWorkspace(ws_del.clone()), w, cx);
                        })));
                }
            }
            pop
        });

        // Floating bottom selection bar
        let sel_list: Vec<String> = {
            let mut v: Vec<String> = self.selected_contexts.iter().cloned().collect();
            v.sort();
            v
        };
        let sel_count = sel_list.len();
        let oa_sel_open = on_action.clone();
        let oa_sel_ws = on_action.clone();

        div()
            .id("home-root")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.bg_default)
            .on_click(cx.listener(|this, _, _, cx| {
                if this.view_menu_open || this.ctx_menu.is_some() {
                    this.view_menu_open = false;
                    this.ctx_menu = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("home-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .px(px(28.0))
                            .pb(px(120.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .child(header)
                            .when(!duplicate_contexts.is_empty(), |el| {
                                let noun = if duplicate_contexts.len() == 1 { "context" } else { "contexts" };
                                el.child(
                                    div()
                                        .w_full()
                                        .max_w(px(container_max_w))
                                        .mb(px(16.0))
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .rounded(px(10.0))
                                        .bg(theme.warning_bg_subtle)
                                        .border_1()
                                        .border_color(theme.warning_border_subtle)
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(icon_svg("icons/alert-triangle.svg", 14.0, theme.warning_icon))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(theme.warning_text)
                                                .child(format!(
                                                    "Duplicate {noun} found ({}). Only the first one is listed.",
                                                    duplicate_contexts.join(", ")
                                                )),
                                        ),
                                )
                            })
                            .child(ws_section)
                            .child(ctx_section),
                    ),
            )
            .child(window_header_bar(
                div().absolute().top_0().left_0().right_0().h(px(44.0)),
            ))
            .child(top_right)
            .when(sel_count > 0, |el| {
                let open_label = format!(
                    "Open {sel_count} {}",
                    if sel_count == 1 { "Context" } else { "Contexts" }
                );
                el.child(
                    div()
                        .absolute()
                        .bottom(px(22.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .px(px(14.0))
                                .py(px(10.0))
                                .rounded(px(24.0))
                                .bg(theme.bg_muted)
                                .border_1()
                                .border_color(theme.border_strong)
                                .shadow_lg()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .children(sel_list.iter().take(3).map(|c| context_pill(c, None, theme))),
                                )
                                .when(sel_count > 3, |e| {
                                    e.child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(theme.text_subtle)
                                            .child(format!("+{}", sel_count - 3)),
                                    )
                                })
                                .when(sel_count > 1, |e| {
                                    e.child(
                                        btn_outline("home-save-ws", "Save as Workspace", theme)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                let mut ctxs: Vec<String> = this.selected_contexts.iter().cloned().collect();
                                                ctxs.sort();
                                                oa_sel_ws(HomeAction::NewWorkspace(ctxs), window, cx);
                                            })),
                                    )
                                })
                                .child(
                                    btn_ghost("home-clear-sel", theme)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.selected_contexts.clear();
                                            cx.notify();
                                        }))
                                        .child("Clear"),
                                )
                                .child(
                                    btn_primary("home-open-selected", open_label, theme).on_click(
                                        cx.listener(move |this, _, window, cx| {
                                            let mut ctxs: Vec<String> = this.selected_contexts.iter().cloned().collect();
                                            ctxs.sort();
                                            this.selected_contexts.clear();
                                            oa_sel_open(HomeAction::OpenContexts(ctxs), window, cx);
                                        }),
                                    ),
                                )
                                .with_animation(
                                    "home-sel-bar-in",
                                    Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
                                    |d, t| d.opacity(t).mb(px((1.0 - t) * -8.0)),
                                ),
                        ),
                )
            })
            .when_some(ctx_menu_el, |el, m| el.child(m))
    }
}

fn menu_row(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    danger: bool,
    theme: &ThemePalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(9.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .hover(|s| s.bg(theme.bg_hover))
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(if danger { theme.danger_text } else { theme.text_default })
        .on_click(on_click)
        .child(icon_svg(icon, 13.0, if danger { theme.danger_icon } else { theme.icon_muted }))
        .child(label)
}
