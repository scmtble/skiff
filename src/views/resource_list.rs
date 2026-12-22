use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{ResourceItem, ResourceSpec, StatusSeverity, find_spec_by_path};
use crate::k8s::runtime;
use crate::k8s::watcher::{WatchUpdate, fetch_node_metrics, fetch_pod_metrics, fetch_resource_list, start_resource_watch};
use crate::theme::ThemePalette;
use crate::ui::components::{
    btn_danger, btn_ghost, context_pill, empty_state, icon_svg, status_dot,
};
use crate::ui::namespace_picker::{NamespacePicker, NamespacePickerEvent};
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::views::types::{DeleteTarget, DetailSubTab};
use gpui::{
    ClipboardItem, Context, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    Subscription, UniformListScrollHandle, div, prelude::*, px, uniform_list,
};
use std::collections::{HashMap, HashSet};
use tokio::task::AbortHandle;

pub enum ListAction {
    OpenDetail {
        context: String,
        namespace: Option<String>,
        name: String,
        spec: ResourceSpec,
        subtab: DetailSubTab,
        new_tab: bool,
    },
    CreateResource(ResourceSpec),
    Delete(Vec<DeleteTarget>),
    Scale {
        context: String,
        namespace: String,
        spec: ResourceSpec,
        name: String,
        replicas: i32,
    },
    Restart {
        context: String,
        namespace: String,
        spec: ResourceSpec,
        name: String,
    },
    OpenShell {
        context: String,
        namespace: String,
        pod: String,
    },
    OpenPortForward {
        context: String,
        namespace: String,
        kind: String,
        name: String,
    },
    OpenPortForwardsModal,
    OpenSettings,
    CycleTheme,
    NamespacesChanged(Vec<String>),
}

#[derive(Debug, Clone)]
struct RowContextMenu {
    uid: String,
    x: f32,
    y: f32,
}

pub struct ResourceListView {
    pub spec: ResourceSpec,
    pool: ClusterPool,
    contexts: Vec<String>,
    namespaces: Vec<String>,
    ns_picker: Entity<NamespacePicker>,
    pending_ns_emit: Option<Vec<String>>,
    items_by_uid: HashMap<String, ResourceItem>,
    filtered_uids: Vec<String>,
    selected_uids: HashSet<String>,
    focused_idx: Option<usize>,
    anchor_idx: Option<usize>,
    row_menu: Option<RowContextMenu>,
    sort_col: usize,
    sort_asc: bool,
    filter_input: Entity<TextInput>,
    filter_query: String,
    loading: bool,
    pending_contexts: HashSet<String>,
    cached_metrics: HashMap<(String, String), (f64, u64)>,
    cached_node_alloc: HashMap<(String, String), (usize, f64, u64)>,
    errors: HashMap<String, String>,
    abort_handles: Vec<AbortHandle>,
    scroll_handle: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _watch_task: Option<gpui::Task<()>>,
    _metrics_task: Option<gpui::Task<()>>,
    _sub: Subscription,
    _ns_sub: Subscription,
    pub theme: ThemePalette,
}

impl Drop for ResourceListView {
    fn drop(&mut self) {
        for h in self.abort_handles.drain(..) {
            h.abort();
        }
    }
}

impl Focusable for ResourceListView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ResourceListView {
    pub fn new(
        spec: ResourceSpec,
        pool: ClusterPool,
        contexts: Vec<String>,
        namespaces: Vec<String>,
        available_namespaces: Vec<String>,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx.new(|cx| TextInput::new("Filter...", theme, cx));
        let sub = cx.subscribe(&filter_input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Changed(val) => {
                this.filter_query = val.clone();
                this.rebuild_filtered();
                cx.notify();
            }
            TextInputEvent::Escaped => {
                this.filter_input.update(cx, |i, cx| i.clear(cx));
                this.filter_query.clear();
                this.rebuild_filtered();
                cx.notify();
            }
            TextInputEvent::Submitted(_) => {}
        });

        let ns_picker = cx.new(|cx| NamespacePicker::new(available_namespaces, namespaces.clone(), theme, cx));
        let ns_sub = cx.subscribe(&ns_picker, |this, _, ev: &NamespacePickerEvent, cx| {
            let NamespacePickerEvent::Changed(nss) = ev;
            this.namespaces = nss.clone();
            this.pending_ns_emit = Some(nss.clone());
            this.restart_watch(cx);
        });

        let mut view = Self {
            spec,
            pool,
            contexts,
            namespaces,
            ns_picker,
            pending_ns_emit: None,
            items_by_uid: HashMap::new(),
            filtered_uids: Vec::new(),
            selected_uids: HashSet::new(),
            focused_idx: None,
            anchor_idx: None,
            row_menu: None,
            sort_col: 0,
            sort_asc: true,
            filter_input,
            filter_query: String::new(),
            loading: true,
            pending_contexts: HashSet::new(),
            cached_metrics: HashMap::new(),
            cached_node_alloc: HashMap::new(),
            errors: HashMap::new(),
            abort_handles: Vec::new(),
            scroll_handle: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            _watch_task: None,
            _metrics_task: None,
            _sub: sub,
            _ns_sub: ns_sub,
            theme,
        };
        view.restart_watch(cx);
        view
    }

    pub fn focus_filter(&self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.filter_input.update(cx, |i, cx| i.focus(window, cx));
    }

    pub fn is_input_focused(&self, window: &gpui::Window, cx: &gpui::App) -> bool {
        self.filter_input.read(cx).focus_handle(cx).is_focused(window)
            || self.ns_picker.read(cx).is_input_focused(window, cx)
    }

    pub fn sync_theme(&mut self, theme: ThemePalette, cx: &mut Context<Self>) {
        self.theme = theme;
        self.filter_input.update(cx, |inp, cx| {
            inp.theme = theme;
            cx.notify();
        });
        self.ns_picker.update(cx, |p, cx| p.sync_theme(theme, cx));
    }

    pub fn set_available_namespaces(&mut self, available: Vec<String>, cx: &mut Context<Self>) {
        self.ns_picker.update(cx, |p, cx| p.set_available(available, cx));
    }

    pub fn update_scope(
        &mut self,
        contexts: Vec<String>,
        namespaces: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if self.contexts != contexts || self.namespaces != namespaces {
            self.contexts = contexts;
            self.namespaces = namespaces.clone();
            self.ns_picker.update(cx, |p, cx| p.set_selected(namespaces, cx));
            self.restart_watch(cx);
        }
    }

    fn metric_key(item: &ResourceItem) -> (String, String) {
        if item.kind == "Node" {
            (item.context.clone(), item.name.clone())
        } else {
            (
                item.context.clone(),
                format!("{}/{}", item.namespace.as_deref().unwrap_or(""), item.name),
            )
        }
    }

    fn apply_cached_metric(&self, item: &mut ResourceItem) {
        if matches!(item.kind.as_str(), "Pod" | "Node") {
            let key = Self::metric_key(item);
            if let Some(&(cpu, mem)) = self.cached_metrics.get(&key) {
                item.apply_metrics(Some(cpu), Some(mem));
            }
            if item.kind == "Node" {
                if let Some(&(pods, cpu_req, mem_req)) = self.cached_node_alloc.get(&key) {
                    item.apply_node_allocation(pods, cpu_req, mem_req);
                }
            }
        }
    }

    pub fn restart_watch(&mut self, cx: &mut Context<Self>) {
        for h in self.abort_handles.drain(..) {
            h.abort();
        }
        self.items_by_uid.clear();
        self.filtered_uids.clear();
        self.selected_uids.clear();
        self.focused_idx = None;
        self.errors.clear();
        self.pending_contexts = self.contexts.iter().cloned().collect();
        self.loading = !self.pending_contexts.is_empty();
        cx.notify();

        let (tx, rx) = async_channel::unbounded();
        self.abort_handles = start_resource_watch(
            self.pool.clone(),
            self.contexts.clone(),
            self.namespaces.clone(),
            self.spec.clone(),
            tx,
        );

        let is_pod = self.spec.kind == "Pod";
        let is_node = self.spec.kind == "Node";
        let pool_m = self.pool.clone();
        let ctxs_m = self.contexts.clone();

        self._watch_task = Some(cx.spawn(async move |this, cx| {
            let mut count = 0usize;
            while let Ok(update) = rx.recv().await {
                let res = this.update(cx, |this, cx| {
                    match update {
                        WatchUpdate::Loading { context } => {
                            this.pending_contexts.insert(context);
                            this.loading = true;
                        }
                        WatchUpdate::Snapshot { context, items } => {
                            this.items_by_uid.retain(|_, v| v.context != context);
                            for mut it in items {
                                this.apply_cached_metric(&mut it);
                                this.items_by_uid.insert(it.uid.clone(), it);
                            }
                            this.errors.remove(&context);
                            this.pending_contexts.remove(&context);
                            this.loading = !this.pending_contexts.is_empty();
                            this.rebuild_filtered();
                        }
                        WatchUpdate::Upsert { context, mut item } => {
                            this.apply_cached_metric(&mut item);
                            this.items_by_uid.insert(item.uid.clone(), item);
                            this.errors.remove(&context);
                            this.pending_contexts.remove(&context);
                            this.loading = !this.pending_contexts.is_empty();
                            count += 1;
                            if count <= 50 || count % 10 == 0 || rx.is_empty() {
                                this.rebuild_filtered();
                            }
                        }
                        WatchUpdate::Delete { uid, .. } => {
                            this.items_by_uid.remove(&uid);
                            this.selected_uids.remove(&uid);
                            this.rebuild_filtered();
                        }
                        WatchUpdate::Error { context, message } => {
                            this.errors.insert(context.clone(), message);
                            this.pending_contexts.remove(&context);
                            this.loading = !this.pending_contexts.is_empty();
                        }
                    }
                    cx.notify();
                });
                if res.is_err() {
                    break;
                }
            }
        }));

        if is_pod || is_node {
            let (mtx, mrx) = async_channel::bounded(2);
            let m_handle = runtime::spawn(async move {
                let pod_spec = find_spec_by_path("v1/Pod", &[]);
                loop {
                    let mut all = HashMap::new();
                    let mut node_alloc: HashMap<(String, String), (usize, f64, u64)> = HashMap::new();
                    for c in &ctxs_m {
                        if is_pod {
                            let m = fetch_pod_metrics(&pool_m, c, None).await;
                            for (k, v) in m {
                                all.insert((c.clone(), k), (v.cpu_m, v.mem_bytes));
                            }
                        } else {
                            let m = fetch_node_metrics(&pool_m, c).await;
                            for (k, v) in m {
                                all.insert((c.clone(), k), (v.cpu_m, v.mem_bytes));
                            }
                            if let Some(ref ps) = pod_spec {
                                if let Ok(pods) = fetch_resource_list(&pool_m, c, &[], ps).await {
                                    for p in pods {
                                        if let Some(nn) = p.raw.pointer("/spec/nodeName").and_then(|v| v.as_str()) {
                                            let entry = node_alloc.entry((c.clone(), nn.to_string())).or_insert((0, 0.0, 0));
                                            entry.0 += 1;
                                            entry.1 += p.cpu_req_m.unwrap_or(0.0);
                                            entry.2 += p.mem_req_bytes.unwrap_or(0);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if mtx.send((all, node_alloc)).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                }
            });
            self.abort_handles.push(m_handle.abort_handle());
            self._metrics_task = Some(cx.spawn(async move |this, cx| {
                while let Ok((metrics, node_alloc)) = mrx.recv().await {
                    let ok = this.update(cx, |this, cx| {
                        this.cached_metrics = metrics;
                        if is_node {
                            this.cached_node_alloc = node_alloc;
                        }
                        for item in this.items_by_uid.values_mut() {
                            let key = Self::metric_key(item);
                            if let Some(&(cpu, mem)) = this.cached_metrics.get(&key) {
                                item.apply_metrics(Some(cpu), Some(mem));
                            }
                            if item.kind == "Node" {
                                if let Some(&(pods, cpu_req, mem_req)) = this.cached_node_alloc.get(&key) {
                                    item.apply_node_allocation(pods, cpu_req, mem_req);
                                }
                            }
                        }
                        this.rebuild_filtered();
                        cx.notify();
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            }));
        } else {
            self._metrics_task = None;
        }
    }

    fn matches_filter(item: &ResourceItem, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        // Support whitespace AND tokens, | OR, ! negation, key=val labels
        for token in query.split_whitespace() {
            let (neg, expr) = match token.strip_prefix('!') {
                Some(rest) if !rest.is_empty() => (true, rest),
                _ => (false, token),
            };
            let matched = expr.split('|').any(|term| {
                let term = term.trim().to_lowercase();
                if term.is_empty() {
                    return true;
                }
                if let Some((k, v)) = term.split_once('=') {
                    item.labels.iter().any(|(lk, lv)| {
                        lk.to_lowercase().contains(k.trim()) && lv.to_lowercase().contains(v.trim())
                    })
                } else {
                    item.name.to_lowercase().contains(&term)
                        || item.namespace.as_deref().unwrap_or("").to_lowercase().contains(&term)
                        || item.status_text.to_lowercase().contains(&term)
                        || item.context.to_lowercase().contains(&term)
                        || item.columns.iter().any(|c| c.to_lowercase().contains(&term))
                }
            });
            if neg && matched {
                return false;
            }
            if !neg && !matched {
                return false;
            }
        }
        true
    }

    fn rebuild_filtered(&mut self) {
        let q = self.filter_query.trim();
        let mut uids: Vec<String> = self
            .items_by_uid
            .values()
            .filter(|item| Self::matches_filter(item, q))
            .map(|i| i.uid.clone())
            .collect();

        let sort_col = self.sort_col;
        let sort_asc = self.sort_asc;
        let cols = self.spec.columns();
        let col_title = cols.get(sort_col).map(|c| c.title).unwrap_or("");
        let map = &self.items_by_uid;
        uids.sort_by(|a, b| {
            let ia = &map[a];
            let ib = &map[b];
            let ord = compare_resource_items(ia, ib, sort_col, col_title);
            if sort_asc { ord } else { ord.reverse() }
        });
        self.filtered_uids = uids;
    }

    fn handle_table_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut gpui::Window,
        on_action: &(impl Fn(ListAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static),
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => {
                if self.row_menu.is_some() {
                    self.row_menu = None;
                } else {
                    self.selected_uids.clear();
                    self.focused_idx = None;
                }
                cx.notify();
            }
            "down" => {
                let len = self.filtered_uids.len();
                if len > 0 {
                    let next = self.focused_idx.map(|i| (i + 1).min(len - 1)).unwrap_or(0);
                    self.focused_idx = Some(next);
                    if let Some(uid) = self.filtered_uids.get(next).cloned() {
                        self.selected_uids.clear();
                        self.selected_uids.insert(uid);
                    }
                    self.scroll_handle.scroll_to_item(next, gpui::ScrollStrategy::Center);
                    cx.notify();
                }
            }
            "up" => {
                let len = self.filtered_uids.len();
                if len > 0 {
                    let prev = self.focused_idx.map(|i| i.saturating_sub(1)).unwrap_or(0);
                    self.focused_idx = Some(prev);
                    if let Some(uid) = self.filtered_uids.get(prev).cloned() {
                        self.selected_uids.clear();
                        self.selected_uids.insert(uid);
                    }
                    self.scroll_handle.scroll_to_item(prev, gpui::ScrollStrategy::Center);
                    cx.notify();
                }
            }
            "enter" => {
                if let Some(idx) = self.focused_idx {
                    if let Some(uid) = self.filtered_uids.get(idx) {
                        if let Some(item) = self.items_by_uid.get(uid) {
                            on_action(
                                ListAction::OpenDetail {
                                    context: item.context.clone(),
                                    namespace: item.namespace.clone(),
                                    name: item.name.clone(),
                                    spec: self.spec.clone(),
                                    subtab: DetailSubTab::Overview,
                                    new_tab: crate::theme::is_primary_modifier(&event.keystroke.modifiers),
                                },
                                window,
                                cx,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub fn render_view(
        &mut self,
        multi_cluster: bool,
        sidebar_width: f32,
        top_offset: f32,
        active_pf_count: usize,
        theme: &ThemePalette,
        window: &mut gpui::Window,
        on_action: impl Fn(ListAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if let Some(nss) = self.pending_ns_emit.take() {
            let oa = on_action.clone();
            window.defer(cx, move |w, cx| {
                oa(ListAction::NamespacesChanged(nss), w, cx);
            });
        }

        // Auto-hide Namespace column when single namespace selected
        let hide_ns_col = self.spec.namespaced && self.namespaces.len() == 1;
        let all_cols = self.spec.columns();
        let visible_cols: Vec<(usize, _)> = all_cols
            .into_iter()
            .enumerate()
            .filter(|(_, c)| !(hide_ns_col && c.title == "Namespace"))
            .collect();

        let count = self.filtered_uids.len();
        let total = self.items_by_uid.len();
        let sel_count = self.selected_uids.len();
        let has_err = !self.errors.is_empty();
        let dot_sev = if has_err {
            StatusSeverity::Error
        } else if self.loading {
            StatusSeverity::Warning
        } else {
            StatusSeverity::Healthy
        };
        let noun = if total == 1 {
            self.spec.kind.as_str()
        } else {
            self.spec.title.as_str()
        };
        let status_label = if sel_count > 0 {
            format!("{sel_count} of {total} selected")
        } else if count != total {
            format!("{count} of {total} {noun}")
        } else {
            format!("{total} {noun}")
        };

        let oa_set = on_action.clone();
        let oa_theme = on_action.clone();
        let oa_pf = on_action.clone();
        let oa_key = on_action.clone();

        // Compact top toolbar: [NamespacePicker] [Filter... ?] [● 1 Node] ... [Delete] [Sliders | Theme | PortForwards]
        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(44.0))
            .px(px(12.0))
            .flex_shrink_0()
            .when(self.spec.namespaced, |el| el.child(self.ns_picker.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .w(px(236.0))
                    .h(px(28.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .bg(theme.bg_subtle)
                    .border_1()
                    .border_color(theme.border_default)
                    .child(div().flex_1().min_w_0().child(self.filter_input.clone()))
                    .when(!self.filter_query.is_empty(), |el| {
                        el.child(
                            div()
                                .id("list-filter-clear")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.filter_input.update(cx, |i, cx| i.clear(cx));
                                    this.filter_query.clear();
                                    this.rebuild_filtered();
                                    cx.notify();
                                }))
                                .child(icon_svg("icons/x.svg", 11.0, theme.icon_muted)),
                        )
                    })
                    .when(self.filter_query.is_empty(), |el| {
                        el.child(
                            div()
                                .size(px(14.0))
                                .rounded_full()
                                .border_1()
                                .border_color(theme.border_strong)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(9.0))
                                .text_color(theme.text_subtle)
                                .child("?"),
                        )
                    }),
            )
            .child(
                div()
                    .id("list-status-reconnect")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .hover(|s| s.bg(theme.bg_hover))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.restart_watch(cx)))
                    .child(status_dot(dot_sev, 6.5, theme))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.text_muted)
                            .whitespace_nowrap()
                            .child(status_label),
                    ),
            )
            .child(div().flex_1())
            .when(sel_count >= 1 && !self.spec.is_helm_virtual, |el| {
                let oa_del = on_action.clone();
                let sp = self.spec.clone();
                let targets: Vec<DeleteTarget> = self
                    .selected_uids
                    .iter()
                    .filter_map(|u| self.items_by_uid.get(u))
                    .map(|item| DeleteTarget {
                        context: item.context.clone(),
                        namespace: item.namespace.clone(),
                        spec: sp.clone(),
                        name: item.name.clone(),
                    })
                    .collect();
                let del_label = if targets.len() > 1 {
                    format!("Delete ({})", targets.len())
                } else {
                    "Delete".to_string()
                };
                if !targets.is_empty() {
                    el.child(
                        btn_danger("list-bulk-del", del_label, theme)
                            .h(px(26.0))
                            .on_click(cx.listener(move |_, _, w, cx| {
                                oa_del(ListAction::Delete(targets.clone()), w, cx);
                            })),
                    )
                } else {
                    el
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        btn_ghost("list-tb-settings", theme)
                            .size(px(28.0))
                            .p_0()
                            .on_click(cx.listener(move |_, _, w, cx| oa_set(ListAction::OpenSettings, w, cx)))
                            .child(icon_svg("icons/sliders.svg", 14.0, theme.icon_muted)),
                    )
                    .child(
                        btn_ghost("list-tb-theme", theme)
                            .size(px(28.0))
                            .p_0()
                            .on_click(cx.listener(move |_, _, w, cx| oa_theme(ListAction::CycleTheme, w, cx)))
                            .child(icon_svg(
                                if theme.is_dark { "icons/moon.svg" } else { "icons/sun.svg" },
                                14.0,
                                theme.icon_muted,
                            )),
                    )
                    .child(
                        btn_ghost("list-tb-pf", theme)
                            .size(px(28.0))
                            .p_0()
                            .on_click(cx.listener(move |_, _, w, cx| oa_pf(ListAction::OpenPortForwardsModal, w, cx)))
                            .child(icon_svg(
                                "icons/plug.svg",
                                14.0,
                                if active_pf_count > 0 { theme.success_icon } else { theme.icon_muted },
                            )),
                    ),
            );

        let total_table_w: f32 = visible_cols.iter().map(|(_, c)| c.width).sum::<f32>()
            + if multi_cluster { 140.0 } else { 0.0 }
            + 24.0;

        // Table Header (dark bg_default header with crisp bottom divider)
        let mut header_row = div()
            .flex()
            .items_center()
            .h(px(32.0))
            .px(px(12.0))
            .bg(theme.bg_default)
            .border_b_1()
            .border_color(theme.border_default)
            .flex_shrink_0()
            .text_size(px(12.0))
            .font_weight(gpui::FontWeight::NORMAL)
            .text_color(theme.text_subtle);

        if multi_cluster {
            header_row = header_row.child(div().w(px(140.0)).flex_shrink_0().pr(px(8.0)).child("Context"));
        }

        for (col_idx, col) in &visible_cols {
            let ci = *col_idx;
            let is_sorted = self.sort_col == ci;
            let arrow = if is_sorted {
                if self.sort_asc { " ↑" } else { " ↓" }
            } else {
                ""
            };
            let mut cell = div()
                .id(("list-col-hdr", ci))
                .w(px(col.width))
                .flex_shrink_0()
                .pr(px(8.0))
                .cursor_pointer()
                .hover(|s| s.text_color(theme.text_default))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.sort_col == ci {
                        this.sort_asc = !this.sort_asc;
                    } else {
                        this.sort_col = ci;
                        this.sort_asc = true;
                    }
                    this.rebuild_filtered();
                    cx.notify();
                }));
            if col.right_align {
                cell = cell.text_right();
            }
            header_row = header_row.child(cell.child(format!("{}{arrow}", col.title)));
        }

        // Virtualized body
        let vis_clone = visible_cols.clone();
        let theme_copy = *theme;
        let spec_clone = self.spec.clone();
        let oa_row = on_action.clone();

        let body_el = if has_err && count == 0 {
            let err_text = self.errors.values().cloned().collect::<Vec<_>>().join("\n");
            empty_state("icons/kubernetes.svg", "Failed to load resources", err_text, theme)
                .into_any_element()
        } else if count == 0 && !self.loading {
            empty_state(
                "icons/layers.svg",
                format!("No {} found", self.spec.title),
                if self.filter_query.is_empty() {
                    "There are no resources matching the current context and namespace filter."
                } else {
                    "Try adjusting your search query."
                },
                theme,
            )
            .into_any_element()
        } else {
            uniform_list(
                "resource-list-uniform",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let mut rows = Vec::with_capacity(range.len());
                    for row_idx in range {
                        let Some(uid) = this.filtered_uids.get(row_idx).cloned() else { continue };
                        let Some(item) = this.items_by_uid.get(&uid) else { continue };

                        let is_selected = this.selected_uids.contains(&uid);
                        let is_focused = this.focused_idx == Some(row_idx);

                        let uid_sel = uid.clone();
                        let uid_rclick = uid.clone();
                        let ctx_n = item.context.clone();
                        let ns_n = item.namespace.clone();
                        let name_n = item.name.clone();
                        let spec_n = spec_clone.clone();
                        let oa_dbl = oa_row.clone();

                        let mut row = div()
                            .id(("res-row", row_idx))
                            .flex()
                            .items_center()
                            .h(px(32.0))
                            .px(px(11.0))
                            .bg(if is_selected {
                                theme_copy.bg_selected
                            } else {
                                theme_copy.transparent()
                            })
                            .when(is_selected, |el| {
                                el.border_1()
                                    .border_color(theme_copy.brand_500)
                                    .rounded(px(3.0))
                            })
                            .when(!is_selected, |el| {
                                el.border_b_1()
                                    .border_color(if is_focused {
                                        theme_copy.brand_500.opacity(0.6)
                                    } else {
                                        theme_copy.border_subtle.opacity(0.6)
                                    })
                            })
                            .hover(|s| {
                                if is_selected { s } else { s.bg(theme_copy.bg_hover) }
                            })
                            .cursor_default()
                            .text_size(px(12.5))
                            // Single click selects, Cmd toggles, Shift range-selects, double-click opens
                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                                this.row_menu = None;
                                window.focus(&this.focus_handle, cx);
                                if ev.click_count() >= 2 {
                                    oa_dbl(
                                        ListAction::OpenDetail {
                                            context: ctx_n.clone(),
                                            namespace: ns_n.clone(),
                                            name: name_n.clone(),
                                            spec: spec_n.clone(),
                                            subtab: DetailSubTab::Overview,
                                            new_tab: crate::theme::is_primary_modifier(&ev.modifiers()),
                                        },
                                        window,
                                        cx,
                                    );
                                    return;
                                }
                                if ev.modifiers().shift {
                                    let anchor = this.anchor_idx.unwrap_or(row_idx);
                                    let lo = anchor.min(row_idx);
                                    let hi = anchor.max(row_idx);
                                    this.selected_uids.clear();
                                    for i in lo..=hi {
                                        if let Some(u) = this.filtered_uids.get(i) {
                                            this.selected_uids.insert(u.clone());
                                        }
                                    }
                                } else if crate::theme::is_primary_modifier(&ev.modifiers()) {
                                    if !this.selected_uids.remove(&uid_sel) {
                                        this.selected_uids.insert(uid_sel.clone());
                                    }
                                    this.anchor_idx = Some(row_idx);
                                } else {
                                    this.selected_uids.clear();
                                    this.selected_uids.insert(uid_sel.clone());
                                    this.anchor_idx = Some(row_idx);
                                }
                                this.focused_idx = Some(row_idx);
                                cx.notify();
                            }))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                if !this.selected_uids.contains(&uid_rclick) {
                                    this.selected_uids.clear();
                                    this.selected_uids.insert(uid_rclick.clone());
                                    this.focused_idx = Some(row_idx);
                                }
                                this.row_menu = Some(RowContextMenu {
                                    uid: uid_rclick.clone(),
                                    x: f32::from(ev.position.x),
                                    y: f32::from(ev.position.y),
                                });
                                cx.notify();
                            }));

                        if multi_cluster {
                            row = row.child(
                                div()
                                    .w(px(140.0))
                                    .flex_shrink_0()
                                    .pr(px(8.0))
                                    .child(context_pill(&item.context, None, &theme_copy)),
                            );
                        }

                        for (c_idx, col_def) in &vis_clone {
                            let val = item.columns.get(*c_idx).map(|s| s.as_str()).unwrap_or("-");
                            let mut cell = div()
                                .w(px(col_def.width))
                                .flex_shrink_0()
                                .pr(px(8.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap();

                            if col_def.right_align {
                                cell = cell.text_right();
                            }
                            if col_def.mono {
                                cell = cell.font_family(crate::theme::MONO_FONT).text_size(px(11.0));
                            }

                            if *c_idx == 0 {
                                // Clean name link (no status dot)
                                let oa_nm = oa_row.clone();
                                let (cn, nsn, nn, spn) = (item.context.clone(), item.namespace.clone(), item.name.clone(), spec_clone.clone());
                                cell = cell
                                    .flex()
                                    .items_center()
                                    .text_color(if is_selected { theme_copy.brand_400 } else { theme_copy.text_default })
                                    .child(
                                        div()
                                            .id(("res-name-link", row_idx))
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .cursor_pointer()
                                            .hover(|s| s.underline().text_color(theme_copy.brand_400))
                                            .on_click(cx.listener(move |_, ev: &gpui::ClickEvent, w, cx| {
                                                cx.stop_propagation();
                                                oa_nm(
                                                    ListAction::OpenDetail {
                                                        context: cn.clone(),
                                                        namespace: nsn.clone(),
                                                        name: nn.clone(),
                                                        spec: spn.clone(),
                                                        subtab: DetailSubTab::Overview,
                                                        new_tab: crate::theme::is_primary_modifier(&ev.modifiers()),
                                                    },
                                                    w,
                                                    cx,
                                                );
                                            }))
                                            .child(val.to_string()),
                                    );
                            } else if spec_clone.kind == "Pod" && col_def.title == "Containers" {
                                let mut dots = div().flex().items_center().gap(px(3.0));
                                for cd in &item.containers {
                                    dots = dots.child(status_dot(cd.state, 7.0, &theme_copy));
                                }
                                cell = cell.flex().items_center().gap(px(6.0)).child(dots).child(
                                    div().text_size(px(11.5)).text_color(theme_copy.text_subtle).child(val.to_string()),
                                );
                            } else if spec_clone.kind == "Node"
                                && matches!(
                                    col_def.title,
                                    "CPU Usage" | "CPU Allocation" | "Memory Usage" | "Memory Allocation"
                                )
                            {
                                let (ratio, bar_color) = match col_def.title {
                                    "CPU Usage" => {
                                        let r = match (item.cpu_usage_m, item.cpu_lim_m) {
                                            (Some(u), Some(c)) if c > 0.0 => (u / c) as f32,
                                            _ => 0.0,
                                        };
                                        (r, theme_copy.dataviz_cpu)
                                    }
                                    "CPU Allocation" => {
                                        let r = match (item.cpu_req_m, item.cpu_lim_m) {
                                            (Some(u), Some(c)) if c > 0.0 => (u / c) as f32,
                                            _ => 0.0,
                                        };
                                        (r, theme_copy.text_muted)
                                    }
                                    "Memory Usage" => {
                                        let r = match (item.mem_usage_bytes, item.mem_lim_bytes) {
                                            (Some(u), Some(c)) if c > 0 => (u as f64 / c as f64) as f32,
                                            _ => 0.0,
                                        };
                                        (r, theme_copy.dataviz_memory)
                                    }
                                    _ => {
                                        let r = match (item.mem_req_bytes, item.mem_lim_bytes) {
                                            (Some(u), Some(c)) if c > 0 => (u as f64 / c as f64) as f32,
                                            _ => 0.0,
                                        };
                                        (r, theme_copy.text_muted)
                                    }
                                };
                                let clamped = ratio.clamp(0.0, 1.0);
                                cell = cell
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .pr(px(16.0))
                                    .child(
                                        div()
                                            .w(px(44.0))
                                            .flex_shrink_0()
                                            .text_size(px(12.0))
                                            .text_color(theme_copy.text_default)
                                            .child(val.to_string()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .h(px(7.0))
                                            .rounded(px(2.0))
                                            .bg(theme_copy.bg_muted)
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .rounded(px(2.0))
                                                    .bg(bar_color)
                                                    .w(gpui::relative(clamped)),
                                            ),
                                    );
                            } else if col_def.title == "Status" || (spec_clone.kind == "Event" && col_def.title == "Type") {
                                let (_, _, status_color, _) = theme_copy.severity_colors(item.severity);
                                cell = cell.text_color(status_color).child(val.to_string());
                            } else {
                                cell = cell.text_color(theme_copy.text_default).child(val.to_string());
                            }

                            row = row.child(cell);
                        }

                        rows.push(row);
                    }
                    rows
                }),
            )
            .flex_1()
            .min_h_0()
            .track_scroll(&self.scroll_handle)
            .into_any_element()
        };

        // Right-click row context menu
        let vp = window.viewport_size();
        let max_menu_x = (f32::from(vp.width) - sidebar_width - 216.0).max(8.0);
        let max_menu_y = (f32::from(vp.height) - top_offset - 280.0).max(44.0);
        let menu_el = self.row_menu.clone().and_then(|rm| {
            let item = self.items_by_uid.get(&rm.uid)?.clone();
            let sp = self.spec.clone();
            let mut pop = div()
                .id("row-ctx-menu")
                .absolute()
                .left(px((rm.x - sidebar_width).clamp(8.0, max_menu_x)))
                .top(px((rm.y - top_offset).clamp(44.0, max_menu_y)))
                .w(px(200.0))
                .p(px(4.0))
                .rounded(px(9.0))
                .bg(theme.bg_elevated)
                .border_1()
                .border_color(theme.border_strong)
                .shadow_lg()
                .flex()
                .flex_col()
                .on_click(|_, _, cx| cx.stop_propagation());

            let oa1 = on_action.clone();
            let (c1, n1, nm1, sp1) = (item.context.clone(), item.namespace.clone(), item.name.clone(), sp.clone());
            pop = pop.child(ctx_menu_row("rm-view", "icons/file-text.svg", "View Details", false, theme, cx.listener(move |this, _, w, cx| {
                this.row_menu = None;
                oa1(ListAction::OpenDetail { context: c1.clone(), namespace: n1.clone(), name: nm1.clone(), spec: sp1.clone(), subtab: DetailSubTab::Overview, new_tab: false }, w, cx);
            })));

            let oa2 = on_action.clone();
            let (c2, n2, nm2, sp2) = (item.context.clone(), item.namespace.clone(), item.name.clone(), sp.clone());
            pop = pop.child(ctx_menu_row("rm-yaml", "icons/file-text.svg", "View YAML", false, theme, cx.listener(move |this, _, w, cx| {
                this.row_menu = None;
                oa2(ListAction::OpenDetail { context: c2.clone(), namespace: n2.clone(), name: nm2.clone(), spec: sp2.clone(), subtab: DetailSubTab::Yaml, new_tab: false }, w, cx);
            })));

            if sp.supports_logs() {
                let oa3 = on_action.clone();
                let (c3, n3, nm3, sp3) = (item.context.clone(), item.namespace.clone(), item.name.clone(), sp.clone());
                pop = pop.child(ctx_menu_row("rm-logs", "icons/activity.svg", "View Logs", false, theme, cx.listener(move |this, _, w, cx| {
                    this.row_menu = None;
                    oa3(ListAction::OpenDetail { context: c3.clone(), namespace: n3.clone(), name: nm3.clone(), spec: sp3.clone(), subtab: DetailSubTab::Logs, new_tab: false }, w, cx);
                })));
            }

            if sp.kind == "Pod" {
                if let Some(ns_s) = item.namespace.clone() {
                    let oa4 = on_action.clone();
                    let (c4, nm4) = (item.context.clone(), item.name.clone());
                    pop = pop.child(ctx_menu_row("rm-shell", "icons/terminal.svg", "Open Shell", false, theme, cx.listener(move |this, _, w, cx| {
                        this.row_menu = None;
                        oa4(ListAction::OpenShell { context: c4.clone(), namespace: ns_s.clone(), pod: nm4.clone() }, w, cx);
                    })));
                }
            }

            if matches!(sp.kind.as_str(), "Pod" | "Service") {
                if let Some(ns_s) = item.namespace.clone() {
                    let oa_pf = on_action.clone();
                    let (cp, np, kp) = (item.context.clone(), item.name.clone(), sp.kind.clone());
                    pop = pop.child(ctx_menu_row("rm-pf", "icons/plug.svg", "Port Forward", false, theme, cx.listener(move |this, _, w, cx| {
                        this.row_menu = None;
                        oa_pf(ListAction::OpenPortForward { context: cp.clone(), namespace: ns_s.clone(), kind: kp.clone(), name: np.clone() }, w, cx);
                    })));
                }
            }

            if sp.supports_scale() {
                if let Some(ns_s) = item.namespace.clone() {
                    let reps = item.raw.pointer("/spec/replicas").and_then(|v| v.as_i64()).unwrap_or(1) as i32;
                    let oa_sc = on_action.clone();
                    let (cs, nms, sps) = (item.context.clone(), item.name.clone(), sp.clone());
                    pop = pop.child(ctx_menu_row("rm-scale", "icons/sliders.svg", "Scale…", false, theme, cx.listener(move |this, _, w, cx| {
                        this.row_menu = None;
                        oa_sc(ListAction::Scale { context: cs.clone(), namespace: ns_s.clone(), spec: sps.clone(), name: nms.clone(), replicas: reps }, w, cx);
                    })));
                }
            }

            if sp.supports_restart() {
                if let Some(ns_s) = item.namespace.clone() {
                    let oa_rs = on_action.clone();
                    let (cr, nmr, spr) = (item.context.clone(), item.name.clone(), sp.clone());
                    pop = pop.child(ctx_menu_row("rm-restart", "icons/refresh.svg", "Rollout Restart", false, theme, cx.listener(move |this, _, w, cx| {
                        this.row_menu = None;
                        oa_rs(ListAction::Restart { context: cr.clone(), namespace: ns_s.clone(), spec: spr.clone(), name: nmr.clone() }, w, cx);
                    })));
                }
            }

            let nm_copy = item.name.clone();
            pop = pop.child(ctx_menu_row("rm-copy", "icons/copy.svg", "Copy Name", false, theme, cx.listener(move |this, _, _, cx| {
                this.row_menu = None;
                cx.write_to_clipboard(ClipboardItem::new_string(nm_copy.clone()));
                cx.notify();
            })));

            if !sp.is_helm_virtual {
                let oa_d = on_action.clone();
                let target = DeleteTarget {
                    context: item.context.clone(),
                    namespace: item.namespace.clone(),
                    spec: sp.clone(),
                    name: item.name.clone(),
                };
                pop = pop.child(ctx_menu_row("rm-del", "icons/trash.svg", "Delete", true, theme, cx.listener(move |this, _, w, cx| {
                    this.row_menu = None;
                    oa_d(ListAction::Delete(vec![target.clone()]), w, cx);
                })));
            }

            Some(pop)
        });

        div()
            .id("res-list-root")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.bg_default)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(move |this, ev, w, cx| {
                this.handle_table_key(ev, w, &oa_key, cx);
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.row_menu.is_some() {
                    this.row_menu = None;
                    cx.notify();
                }
                this.ns_picker.update(cx, |p, cx| {
                    if p.open {
                        p.open = false;
                        cx.notify();
                    }
                });
            }))
            .child(toolbar)
            .child(
                div()
                    .id("res-table-hscroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_x_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .h_full()
                            .w_full()
                            .min_w(px(total_table_w))
                            .child(header_row)
                            .child(body_el),
                    ),
            )
            .when_some(menu_el, |el, m| el.child(m))
    }
}

fn ctx_menu_row(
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
        .py(px(5.5))
        .rounded(px(5.0))
        .hover(|s| s.bg(theme.bg_hover))
        .cursor_pointer()
        .text_size(px(12.0))
        .text_color(if danger { theme.danger_text } else { theme.text_default })
        .on_click(on_click)
        .child(icon_svg(icon, 12.5, if danger { theme.danger_icon } else { theme.icon_muted }))
        .child(label)
}

fn parse_ratio(s: &str) -> Option<(i64, i64)> {
    let (a, b) = s.split_once('/')?;
    Some((a.trim().parse::<i64>().ok()?, b.trim().parse::<i64>().ok()?))
}

fn compare_resource_items(
    ia: &ResourceItem,
    ib: &ResourceItem,
    sort_col: usize,
    col_title: &str,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let ord = match col_title {
        // Newer created_at = smaller Age
        "Age" => ib.created_at.cmp(&ia.created_at),
        "Restarts" => ia.restarts.cmp(&ib.restarts),
        "CPU" | "CPU Usage" => {
            let a = ia.cpu_usage_m.or(ia.cpu_lim_m).unwrap_or(-1.0);
            let b = ib.cpu_usage_m.or(ib.cpu_lim_m).unwrap_or(-1.0);
            a.total_cmp(&b)
        }
        "CPU Allocation" => {
            let a = ia.cpu_req_m.unwrap_or(-1.0);
            let b = ib.cpu_req_m.unwrap_or(-1.0);
            a.total_cmp(&b)
        }
        "Memory" | "Memory Usage" => {
            let a = ia.mem_usage_bytes.or(ia.mem_lim_bytes).unwrap_or(0);
            let b = ib.mem_usage_bytes.or(ib.mem_lim_bytes).unwrap_or(0);
            a.cmp(&b)
        }
        "Memory Allocation" => {
            let a = ia.mem_req_bytes.unwrap_or(0);
            let b = ib.mem_req_bytes.unwrap_or(0);
            a.cmp(&b)
        }
        "Pods" => ia.node_pods_count.unwrap_or(0).cmp(&ib.node_pods_count.unwrap_or(0)),
        "Ready" | "Containers" | "Completions" => {
            let va = ia.columns.get(sort_col).map(|s| s.as_str()).unwrap_or("");
            let vb = ib.columns.get(sort_col).map(|s| s.as_str()).unwrap_or("");
            match (parse_ratio(va), parse_ratio(vb)) {
                (Some(ra), Some(rb)) => ra.cmp(&rb),
                _ => va.cmp(vb),
            }
        }
        "Keys" | "Rev" | "Desired" | "Current" | "Available" | "Up-to-date" | "Active" | "Count" | "Replicas" => {
            let va = ia.columns.get(sort_col).map(|s| s.as_str()).unwrap_or("");
            let vb = ib.columns.get(sort_col).map(|s| s.as_str()).unwrap_or("");
            match (va.parse::<i64>(), vb.parse::<i64>()) {
                (Ok(na), Ok(nb)) => na.cmp(&nb),
                _ => va.cmp(vb),
            }
        }
        _ => {
            let va = ia.columns.get(sort_col).map(|s| s.as_str()).unwrap_or("");
            let vb = ib.columns.get(sort_col).map(|s| s.as_str()).unwrap_or("");
            va.to_lowercase().cmp(&vb.to_lowercase())
        }
    };
    if ord == Ordering::Equal {
        ia.name.cmp(&ib.name)
    } else {
        ord
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::k8s::resources::find_spec_by_path;
    use serde_json::json;

    #[test]
    fn test_smart_sorting() {
        let pod_spec = find_spec_by_path("v1/Pod", &[]).unwrap();
        let mut p1 = ResourceItem::from_json(
            "c1",
            &pod_spec,
            json!({
                "metadata": { "name": "a", "namespace": "default", "creationTimestamp": "2026-01-01T00:00:00Z" },
                "spec": { "containers": [{ "name": "app" }] },
                "status": { "phase": "Running", "containerStatuses": [{ "name": "app", "ready": true, "restartCount": 10 }] }
            }),
        );
        let mut p2 = ResourceItem::from_json(
            "c1",
            &pod_spec,
            json!({
                "metadata": { "name": "b", "namespace": "default", "creationTimestamp": "2026-01-02T00:00:00Z" },
                "spec": { "containers": [{ "name": "app" }] },
                "status": { "phase": "Running", "containerStatuses": [{ "name": "app", "ready": true, "restartCount": 2 }] }
            }),
        );
        p1.apply_metrics(Some(250.0), Some(200 * 1024 * 1024));
        p2.apply_metrics(Some(50.0), Some(1024 * 1024 * 1024));

        // Restarts: 2 < 10
        assert_eq!(compare_resource_items(&p2, &p1, 3, "Restarts"), std::cmp::Ordering::Less);
        // Age: p2 is newer -> smaller Age than p1
        assert_eq!(compare_resource_items(&p2, &p1, 8, "Age"), std::cmp::Ordering::Less);
        // CPU: 50m < 250m
        assert_eq!(compare_resource_items(&p2, &p1, 5, "CPU"), std::cmp::Ordering::Less);
        // Memory: 200Mi < 1Gi
        assert_eq!(compare_resource_items(&p1, &p2, 6, "Memory"), std::cmp::Ordering::Less);
    }
}
