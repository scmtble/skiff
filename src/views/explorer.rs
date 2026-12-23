use crate::k8s::resources::{CrdSpec, builtin_nav_groups};
use crate::preferences::Preferences;
use crate::theme::{ThemePalette, hash_context_index};
use crate::ui::components::{btn_ghost, context_pill, icon_svg, key_hint};
use crate::ui::text_input::TextInput;
use crate::views::types::TabContent;
use gpui::{Context, Entity, MouseButton, deferred, div, prelude::*, px};
use std::collections::{BTreeMap, HashSet};

pub enum SidebarAction {
    GoHome,
    GoBack,
    GoForward,
    NavigateNav(String),
    OpenNavInNewTab(String),
    ToggleGroup(String),
    RefreshCrds,
    OpenCommandPalette,
    OpenCreateResource,
    ToggleContextDropdown,
    ToggleContext(String),
    OnlyContext(String),
    SaveAsWorkspace,
    SelectTab(usize),
    CloseTab(usize),
    DuplicateTab,
}

pub struct SidebarState {
    pub width_px: f32,
    pub dragging_resize: bool,
    pub drag_start_x: f32,
    pub drag_start_w: f32,
    pub expanded_groups: HashSet<String>,
    pub context_dropdown_open: bool,
    pub crd_filter_input: Entity<TextInput>,
}

impl SidebarState {
    pub fn new(theme: ThemePalette, cx: &mut Context<crate::views::app::SkiffApp>) -> Self {
        let mut expanded_groups = HashSet::new();
        expanded_groups.insert("Favorites".to_string());
        expanded_groups.insert("Overview".to_string());
        expanded_groups.insert("Cluster".to_string());
        expanded_groups.insert("Workloads".to_string());
        let crd_filter_input = cx.new(|cx| {
            let mut input = TextInput::new("Filter CRDs...", theme, cx);
            input.text_size_px = 12.0;
            input
        });
        Self {
            width_px: 214.0,
            dragging_resize: false,
            drag_start_x: 0.0,
            drag_start_w: 214.0,
            expanded_groups,
            context_dropdown_open: false,
            crd_filter_input,
        }
    }

    pub fn sync_theme(&self, theme: ThemePalette, cx: &mut Context<crate::views::app::SkiffApp>) {
        self.crd_filter_input.update(cx, |i, cx| {
            i.theme = theme;
            cx.notify();
        });
    }
}

/// Split a CRD API group like `helm.cattle.io` into `(root_domain, optional_subdomain)`.
fn split_crd_domain(group: &str) -> (String, Option<String>) {
    let parts: Vec<&str> = group.split('.').collect();
    if parts.len() >= 3 {
        let root = format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]);
        let sub = parts[..parts.len() - 2].join(".");
        (root, Some(sub))
    } else {
        (group.to_string(), None)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_explorer_shell(
    sidebar: &SidebarState,
    active_contexts: &[String],
    all_context_names: &[String],
    crds: &[CrdSpec],
    prefs: &Preferences,
    tabs: &[TabContent],
    active_tab_idx: usize,
    can_go_back: bool,
    can_go_forward: bool,
    theme: &ThemePalette,
    viewport_content: gpui::AnyElement,
    on_action: impl Fn(SidebarAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let active_path = tabs.get(active_tab_idx).map(|t| t.path()).unwrap_or_default();
    let crd_query = sidebar.crd_filter_input.read(cx).value().trim().to_lowercase();

    let oa_back = on_action.clone();
    let oa_fwd = on_action.clone();
    let oa_ctx_dd = on_action.clone();
    let oa_home = on_action.clone();
    let oa_save_ws = on_action.clone();
    let oa_cmd = on_action.clone();
    let oa_create = on_action.clone();
    let oa_ref_crds = on_action.clone();

    let ctx_label = match active_contexts.len() {
        0 => "No context".to_string(),
        1 => active_contexts[0].clone(),
        n => format!("{n} clusters"),
    };

    let mut side = div()
        .w(px(sidebar.width_px))
        .flex_shrink_0()
        .h_full()
        .bg(theme.bg_card)
        .border_r_1()
        .border_color(theme.border_default)
        .flex()
        .flex_col()
        .relative();

    // Row 1: Traffic lights clearance + Back / Forward arrows (← →)
    side = side.child(
        div()
            .h(px(36.0))
            .flex()
            .items_center()
            .justify_end()
            .pr(px(10.0))
            .pt(px(2.0))
            .gap(px(4.0))
            .flex_shrink_0()
            .child(
                div()
                    .id("sb-back-btn")
                    .size(px(24.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(can_go_back, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(move |_, _, w, cx| oa_back(SidebarAction::GoBack, w, cx)))
                    })
                    .child(icon_svg(
                        "icons/arrow-left.svg",
                        14.0,
                        if can_go_back { theme.icon_default } else { theme.text_disabled },
                    )),
            )
            .child(
                div()
                    .id("sb-fwd-btn")
                    .size(px(24.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(can_go_forward, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(move |_, _, w, cx| oa_fwd(SidebarAction::GoForward, w, cx)))
                    })
                    .child(icon_svg(
                        "icons/arrow-right.svg",
                        14.0,
                        if can_go_forward { theme.icon_default } else { theme.text_disabled },
                    )),
            ),
    );

    // Row 2: Active Context Switcher with circular Kubernetes icon + floating dropdown
    let first_ctx = active_contexts.first().cloned().unwrap_or_default();
    let c_idx = prefs
        .contexts
        .get(&first_ctx)
        .and_then(|p| p.color)
        .unwrap_or_else(|| hash_context_index(&first_ctx));
    let (c_bg, c_border, c_text) = theme.cluster_color(c_idx);

    side = side.child(
        div()
            .relative()
            .px(px(10.0))
            .pb(px(10.0))
            .flex_shrink_0()
            .child(
                div()
                    .id("sb-ctx-btn")
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .h(px(38.0))
                    .px(px(9.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_default)
                    .border_1()
                    .border_color(if sidebar.context_dropdown_open {
                        theme.border_strong
                    } else {
                        theme.border_default
                    })
                    .hover(|s| s.border_color(theme.border_strong))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, w, cx| {
                        cx.stop_propagation();
                        oa_ctx_dd(SidebarAction::ToggleContextDropdown, w, cx);
                    }))
                    .child(
                        div()
                            .size(px(22.0))
                            .rounded_full()
                            .bg(c_bg)
                            .border_1()
                            .border_color(c_border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .child(icon_svg("icons/kubernetes.svg", 13.0, c_text)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_strong)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(ctx_label),
                    ),
            )
            .when(sidebar.context_dropdown_open, |el| {
                let mut list = div()
                    .id("sb-ctx-list")
                    .max_h(px(280.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.0));

                for (i, cn) in all_context_names.iter().enumerate() {
                    let is_on = active_contexts.contains(cn);
                    let c_toggle = cn.clone();
                    let c_only = cn.clone();
                    let oa_tog = on_action.clone();
                    let oa_only = on_action.clone();
                    list = list.child(
                        div()
                            .id(("sb-ctx-opt", i))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .px(px(7.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(theme.bg_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, w, cx| {
                                cx.stop_propagation();
                                oa_tog(SidebarAction::ToggleContext(c_toggle.clone()), w, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size(px(13.0))
                                            .rounded(px(3.0))
                                            .border_1()
                                            .border_color(if is_on { theme.brand_500 } else { theme.border_strong })
                                            .bg(if is_on { theme.brand_600 } else { theme.transparent() })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .when(is_on, |e| e.child(icon_svg("icons/check.svg", 9.0, theme.text_on_color))),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(if is_on { theme.text_strong } else { theme.text_muted })
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(cn.clone()),
                                    ),
                            )
                            .when(is_on && active_contexts.len() > 1, |e| {
                                e.child(
                                    div()
                                        .id(("sb-ctx-only", i))
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(3.0))
                                        .hover(|s| s.bg(theme.bg_pressed))
                                        .text_size(px(10.5))
                                        .text_color(theme.brand_400)
                                        .on_click(cx.listener(move |_, _, w, cx| {
                                            cx.stop_propagation();
                                            oa_only(SidebarAction::OnlyContext(c_only.clone()), w, cx);
                                        }))
                                        .child("Only"),
                                )
                            }),
                    );
                }

                let mut dd = div()
                    .id("sb-ctx-popover")
                    .occlude()
                    .absolute()
                    .top(px(42.0))
                    .left(px(10.0))
                    .w(px(240.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .p(px(6.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(list)
                    .child(div().h(px(1.0)).my(px(4.0)).bg(theme.border_subtle));

                if active_contexts.len() > 1 {
                    dd = dd.child(
                        div()
                            .id("sb-ctx-save-ws")
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(7.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(theme.bg_hover))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(theme.brand_400)
                            .on_click(cx.listener(move |_, _, w, cx| {
                                cx.stop_propagation();
                                oa_save_ws(SidebarAction::SaveAsWorkspace, w, cx);
                            }))
                            .child(icon_svg("icons/layers.svg", 12.0, theme.brand_400))
                            .child("Save as Workspace"),
                    );
                }
                dd = dd.child(
                    div()
                        .id("sb-ctx-home")
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(7.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .hover(|s| s.bg(theme.bg_hover))
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .on_click(cx.listener(move |_, _, w, cx| {
                            cx.stop_propagation();
                            oa_home(SidebarAction::GoHome, w, cx);
                        }))
                        .child(
                            div().flex().items_center().gap(px(6.0))
                                .child(icon_svg("icons/arrow-left.svg", 12.0, theme.icon_muted))
                                .child("All Contexts"),
                        )
                        .child(key_hint(
                            &[if cfg!(target_os = "macos") { "⌘O" } else { "Ctrl+O" }],
                            theme,
                        )),
                );
                el.child(deferred(dd).with_priority(2))
            }),
    );

    // Row 3: Joined Search (⌘K) + Create (+) Bar
    side = side.child(
        div()
            .flex()
            .items_center()
            .h(px(30.0))
            .mx(px(10.0))
            .mb(px(10.0))
            .overflow_hidden()
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border_default)
            .bg(theme.bg_default)
            .flex_shrink_0()
            .child(
                div()
                    .id("sb-cmd-btn")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(9.0))
                    .hover(|s| s.bg(theme.bg_hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, w, cx| oa_cmd(SidebarAction::OpenCommandPalette, w, cx)))
                    .child(
                        div().flex().items_center().gap(px(6.0))
                            .child(icon_svg("icons/search.svg", 13.0, theme.icon_muted))
                            .child(div().text_size(px(12.5)).text_color(theme.text_placeholder).child("Search")),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_placeholder)
                            .child(if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl+K" }),
                    ),
            )
            .child(
                div()
                    .id("sb-create-btn")
                    .w(px(30.0))
                    .h_full()
                    .border_l_1()
                    .border_color(theme.border_default)
                    .hover(|s| s.bg(theme.bg_hover))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, w, cx| oa_create(SidebarAction::OpenCreateResource, w, cx)))
                    .child(icon_svg("icons/plus.svg", 14.0, theme.icon_default)),
            ),
    );

    // Row 4: Pinned Favorites (only when user has favorites)
    if !prefs.favorites.is_empty() {
        let items: Vec<(String, String)> = prefs
            .favorites
            .iter()
            .map(|fp| (fp.clone(), fp.split('/').last().unwrap_or(fp).to_string()))
            .collect();
        side = side.child(
            div()
                .px(px(8.0))
                .pb(px(6.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_shrink_0()
                .child(render_nav_group(
                    "Favorites",
                    "icons/star.svg",
                    sidebar.expanded_groups.contains("Favorites"),
                    items,
                    &active_path,
                    theme,
                    on_action.clone(),
                    cx,
                )),
        );
    }

    // Row 5: Scrollable Navigation Tree (stretches all the way to bottom Terminal bar)
    let mut nav = div()
        .id("sidebar-nav-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(8.0))
        .pb(px(12.0))
        .flex()
        .flex_col()
        .gap(px(4.0));

    nav = nav.child(render_nav_group(
        "Overview",
        "icons/grid.svg",
        sidebar.expanded_groups.contains("Overview"),
        vec![
            ("health".to_string(), "Health".to_string()),
            ("resources".to_string(), "Resources".to_string()),
        ],
        &active_path,
        theme,
        on_action.clone(),
        cx,
    ));

    for g in builtin_nav_groups() {
        let items = g.items.into_iter().map(|sp| (sp.path, sp.title)).collect();
        nav = nav.child(render_nav_group(
            g.label,
            g.icon,
            sidebar.expanded_groups.contains(g.label),
            items,
            &active_path,
            theme,
            on_action.clone(),
            cx,
        ));
    }

    // CRDs section: [Filter CRDs...] [↻] + 2-level domain hierarchy
    if !crds.is_empty() {
        // root_domain -> optional subdomain -> Vec<(path, kind)>
        let mut tree: BTreeMap<String, BTreeMap<String, Vec<(String, String)>>> = BTreeMap::new();
        for crd in crds {
            if !crd_query.is_empty()
                && !crd.kind.to_lowercase().contains(&crd_query)
                && !crd.group.to_lowercase().contains(&crd_query)
            {
                continue;
            }
            let (root, sub) = split_crd_domain(&crd.group);
            tree.entry(root)
                .or_default()
                .entry(sub.unwrap_or_default())
                .or_default()
                .push((crd.path(), crd.kind.clone()));
        }

        let mut crd_section = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .mt(px(8.0))
            .pt(px(10.0))
            .border_t_1()
            .border_color(theme.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(2.0))
                    .mb(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(theme.bg_default)
                            .border_1()
                            .border_color(theme.border_default)
                            .child(sidebar.crd_filter_input.clone()),
                    )
                    .child(
                        div()
                            .id("sb-crd-refresh")
                            .size(px(26.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(theme.bg_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, w, cx| oa_ref_crds(SidebarAction::RefreshCrds, w, cx)))
                            .child(icon_svg("icons/refresh.svg", 13.0, theme.icon_muted)),
                    ),
            );

        if tree.is_empty() && !crd_query.is_empty() {
            crd_section = crd_section.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(11.5))
                    .text_color(theme.text_subtle)
                    .child(format!("No CRDs match \"{crd_query}\"")),
            );
        } else {
            for (root_domain, subs) in tree {
                let root_key = format!("crd-root:{root_domain}");
                let root_open = !crd_query.is_empty() || !sidebar.expanded_groups.contains(&format!("collapsed:{root_key}"));
                let oa_rt = on_action.clone();
                let toggle_key = format!("collapsed:{root_key}");

                let mut root_el = div().flex().flex_col().child(
                    div()
                        .id(gpui::SharedString::from(format!("crd-root-{root_domain}")))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(6.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .hover(|s| s.bg(theme.bg_hover))
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, w, cx| {
                            oa_rt(SidebarAction::ToggleGroup(toggle_key.clone()), w, cx);
                        }))
                        .child(icon_svg("icons/puzzle.svg", 13.0, theme.brand_500))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(theme.text_subtle)
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(root_domain.clone()),
                        ),
                );

                if root_open {
                    let mut root_children = div()
                        .ml(px(12.0))
                        .border_l_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_col();

                    for (sub_name, items) in subs {
                        if sub_name.is_empty() {
                            for (path, title) in items {
                                root_children = root_children.child(render_nav_leaf(
                                    &root_domain,
                                    path,
                                    title,
                                    &active_path,
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                        } else {
                            let sub_key = format!("collapsed:crd-sub:{root_domain}:{sub_name}");
                            let sub_open = !crd_query.is_empty() || !sidebar.expanded_groups.contains(&sub_key);
                            let oa_st = on_action.clone();
                            let sk_c = sub_key.clone();
                            root_children = root_children.child(
                                div()
                                    .id(gpui::SharedString::from(format!("crd-sub-{root_domain}-{sub_name}")))
                                    .pl(px(10.0))
                                    .pr(px(6.0))
                                    .py(px(4.0))
                                    .rounded_r(px(5.0))
                                    .hover(|s| s.bg(theme.bg_hover))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_subtle)
                                    .on_click(cx.listener(move |_, _, w, cx| {
                                        oa_st(SidebarAction::ToggleGroup(sk_c.clone()), w, cx);
                                    }))
                                    .child(sub_name.clone()),
                            );
                            if sub_open {
                                let mut sub_col = div()
                                    .ml(px(12.0))
                                    .border_l_1()
                                    .border_color(theme.border_subtle)
                                    .flex()
                                    .flex_col();
                                for (path, title) in items {
                                    sub_col = sub_col.child(render_nav_leaf(
                                        &sub_name,
                                        path,
                                        title,
                                        &active_path,
                                        theme,
                                        on_action.clone(),
                                        cx,
                                    ));
                                }
                                root_children = root_children.child(sub_col);
                            }
                        }
                    }
                    root_el = root_el.child(root_children);
                }

                crd_section = crd_section.child(root_el);
            }
        }
        nav = nav.child(crd_section);
    }

    side = side.child(nav);

    // Draggable right resize handle
    side = side.child(
        div()
            .id("sb-resize-handle")
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-2.0))
            .w(px(5.0))
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .hover(|s| s.bg(theme.brand_500.opacity(0.45)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, _, _| {
                this.sidebar.dragging_resize = true;
                this.sidebar.drag_start_x = f32::from(ev.position.x);
                this.sidebar.drag_start_w = this.sidebar.width_px;
            })),
    );

    // Right column: Tab Bar ONLY when tabs.len() > 1
    let mut main_col = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.bg_default);

    if tabs.len() > 1 {
        let oa_dup = on_action.clone();
        let mut tab_bar = div()
            .flex()
            .items_center()
            .p(px(4.0))
            .gap(px(4.0))
            .bg(theme.bg_card)
            .border_b_1()
            .border_color(theme.border_default)
            .flex_shrink_0()
            .overflow_hidden();

        for (i, tab) in tabs.iter().enumerate() {
            let is_active = i == active_tab_idx;
            let oa_sel = on_action.clone();
            let oa_cls = on_action.clone();
            tab_bar = tab_bar.child(
                div()
                    .id(("exp-tab", i))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(26.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .bg(if is_active { theme.bg_default } else { theme.transparent() })
                    .border_1()
                    .border_color(if is_active { theme.border_default } else { theme.transparent() })
                    .hover(|s| if is_active { s } else { s.bg(theme.bg_hover) })
                    .text_size(px(12.0))
                    .text_color(if is_active { theme.text_strong } else { theme.text_subtle })
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, w, cx| oa_sel(SidebarAction::SelectTab(i), w, cx)))
                    .child(icon_svg(tab.icon(), 12.0, if is_active { theme.brand_400 } else { theme.icon_muted }))
                    .child(div().max_w(px(160.0)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(tab.title()))
                    .child(
                        div()
                            .id(("exp-tab-x", i))
                            .p(px(2.0))
                            .rounded(px(3.0))
                            .hover(|s| s.bg(theme.bg_pressed))
                            .on_click(cx.listener(move |_, _, w, cx| {
                                cx.stop_propagation();
                                oa_cls(SidebarAction::CloseTab(i), w, cx);
                            }))
                            .child(icon_svg("icons/x.svg", 10.0, theme.icon_muted)),
                    ),
            );
        }

        tab_bar = tab_bar.child(
            btn_ghost("exp-new-tab", theme)
                .h(px(24.0))
                .px(px(5.0))
                .on_click(cx.listener(move |_, _, w, cx| oa_dup(SidebarAction::DuplicateTab, w, cx)))
                .child(icon_svg("icons/plus.svg", 12.5, theme.icon_muted)),
        );

        if active_contexts.len() > 1 {
            let mut pills = div().flex().items_center().gap(px(4.0)).ml_auto().pr(px(4.0)).flex_shrink_0();
            for c in active_contexts.iter().take(3) {
                pills = pills.child(context_pill(c, None, theme));
            }
            tab_bar = tab_bar.child(pills);
        }

        main_col = main_col.child(tab_bar);
    }

    main_col = main_col.child(div().flex_1().min_h_0().w_full().child(viewport_content));

    div()
        .id("explorer-shell-root")
        .flex()
        .size_full()
        .overflow_hidden()
        .on_click(cx.listener(|this, _, _, cx| {
            if this.sidebar.context_dropdown_open {
                this.sidebar.context_dropdown_open = false;
                cx.notify();
            }
        }))
        .child(side)
        .child(main_col)
}

#[allow(clippy::too_many_arguments)]
fn render_nav_group(
    label: &str,
    icon: &'static str,
    expanded: bool,
    items: Vec<(String, String)>,
    active_path: &str,
    theme: &ThemePalette,
    on_action: impl Fn(SidebarAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> gpui::Div {
    let grp_key = label.to_string();
    let oa_toggle = on_action.clone();
    let mut group = div().flex().flex_col().child(
        div()
            .id(gpui::SharedString::from(format!("nav-grp-{label}")))
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(6.0))
            .py(px(6.0))
            .rounded(px(5.0))
            .hover(|s| s.bg(theme.bg_hover))
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, w, cx| oa_toggle(SidebarAction::ToggleGroup(grp_key.clone()), w, cx)))
            .child(icon_svg(icon, 14.0, theme.icon_muted))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(gpui::FontWeight::NORMAL)
                    .text_color(theme.text_subtle)
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(label.to_string()),
            ),
    );

    if expanded {
        let mut list = div()
            .ml(px(12.0))
            .mb(px(6.0))
            .border_l_1()
            .border_color(theme.border_subtle)
            .flex()
            .flex_col()
            .gap(px(1.0));
        for (path, title) in items {
            list = list.child(render_nav_leaf(label, path, title, active_path, theme, on_action.clone(), cx));
        }
        group = group.child(list);
    }

    group
}

fn render_nav_leaf(
    scope: &str,
    path: String,
    title: String,
    active_path: &str,
    theme: &ThemePalette,
    on_action: impl Fn(SidebarAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> gpui::Stateful<gpui::Div> {
    let is_active = active_path == path;
    let p_nav = path.clone();
    let p_mid = path.clone();
    let oa_nav = on_action.clone();
    let oa_mid = on_action;

    div()
        .id(gpui::SharedString::from(format!("nav-item-{scope}-{path}")))
        .relative()
        .flex()
        .items_center()
        .pl(px(11.0))
        .pr(px(8.0))
        .py(px(5.5))
        .rounded_r(px(5.0))
        .bg(if is_active { theme.bg_muted } else { theme.transparent() })
        .hover(|s| if is_active { s } else { s.bg(theme.bg_hover) })
        .cursor_pointer()
        .on_click(cx.listener(move |_, ev: &gpui::ClickEvent, w, cx| {
            if crate::theme::is_primary_modifier(&ev.modifiers()) {
                oa_nav(SidebarAction::OpenNavInNewTab(p_nav.clone()), w, cx);
            } else {
                oa_nav(SidebarAction::NavigateNav(p_nav.clone()), w, cx);
            }
        }))
        .on_mouse_down(MouseButton::Middle, cx.listener(move |_, _, w, cx| {
            oa_mid(SidebarAction::OpenNavInNewTab(p_mid.clone()), w, cx);
        }))
        .when(is_active, |el| {
            el.child(
                div()
                    .absolute()
                    .left(px(-1.0))
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(theme.brand_500),
            )
        })
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(if is_active { gpui::FontWeight::MEDIUM } else { gpui::FontWeight::NORMAL })
                .text_color(if is_active { theme.text_strong } else { theme.text_default })
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(title),
        )
}
