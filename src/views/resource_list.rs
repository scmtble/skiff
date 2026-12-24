use crate::k8s::cache::{WatchSubscription, wait_any_change};
use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{
    ResourceItem, ResourceSpec, StatusSeverity, find_spec_by_path, format_bytes_parts,
    format_cpu_parts, workload_selector_matches,
};
use crate::k8s::runtime;
use crate::preferences::MetricsRefreshInterval;
use crate::theme::ThemePalette;
use crate::ui::components::{
    btn_copy_permalink, btn_danger, btn_ghost, btn_outline, btn_refresh_metrics, context_pill,
    empty_state, icon_svg, no_window_drag, status_dot, window_header_bar,
};
use crate::ui::namespace_picker::{NamespacePicker, NamespacePickerEvent};
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::views::types::{CompareTarget, DeleteTarget, DetailSubTab};
use gpui::{
    Animation, AnimationExt, ClipboardItem, Context, CursorStyle, Entity, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, ScrollHandle, Subscription, UniformListScrollHandle, deferred, div,
    ease_out_quint, point, prelude::*, px, uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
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
    Compare(CompareTarget, CompareTarget),
    NamespacesChanged(Vec<String>),
    ColumnWidthsChanged {
        path: String,
        widths: HashMap<String, f32>,
    },
    HiddenColumnsChanged {
        path: String,
        hidden: Vec<String>,
    },
    SortChanged {
        path: String,
        column: usize,
        ascending: bool,
    },
    Toast {
        title: String,
        message: Option<String>,
        is_error: bool,
    },
}

#[derive(Debug, Clone)]
struct DraggingCol {
    title: String,
    start_x: f32,
    start_w: f32,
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
    cached_metrics: HashMap<(String, String), (f64, u64)>,
    cached_node_alloc: HashMap<(String, String), (usize, usize, f64, u64)>,
    cached_workload_pods: Vec<ResourceItem>,
    col_widths: HashMap<String, f32>,
    hidden_cols: HashSet<String>,
    col_menu_open: bool,
    metrics_interval: MetricsRefreshInterval,
    dragging_col: Option<DraggingCol>,
    pending_col_widths_emit: Option<HashMap<String, f32>>,
    pending_hidden_cols_emit: Option<Vec<String>>,
    pending_sort_emit: Option<(usize, bool)>,
    pending_toast_emit: Option<(String, Option<String>, bool)>,
    errors: HashMap<String, String>,
    abort_handles: Vec<AbortHandle>,
    scroll_handle: UniformListScrollHandle,
    hscroll: ScrollHandle,
    hscroll_drag: Option<(f32, f32, f32, f32)>,
    focus_handle: FocusHandle,
    _watch_task: Option<gpui::Task<()>>,
    _metrics_task: Option<gpui::Task<()>>,
    _manual_metrics_task: Option<gpui::Task<()>>,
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
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        spec: ResourceSpec,
        pool: ClusterPool,
        contexts: Vec<String>,
        namespaces: Vec<String>,
        available_namespaces: Vec<String>,
        saved_col_widths: HashMap<String, f32>,
        saved_hidden_cols: Vec<String>,
        saved_sort: Option<crate::preferences::TableSortPref>,
        metrics_interval: MetricsRefreshInterval,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx.new(|cx| TextInput::new("Filter...", theme, cx).with_text_size(14.0));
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

        let init_cols = spec.columns();
        let (default_sort_col, default_sort_asc) = if let Some(s) = saved_sort {
            if s.column < init_cols.len() {
                (s.column, s.ascending)
            } else {
                (0, true)
            }
        } else if let Some(idx) = init_cols.iter().position(|c| c.title == "Name") {
            (idx, true)
        } else if let Some(idx) = init_cols.iter().position(|c| c.title == "Last Seen") {
            (idx, false)
        } else {
            (0, true)
        };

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
            sort_col: default_sort_col,
            sort_asc: default_sort_asc,
            filter_input,
            filter_query: String::new(),
            loading: true,
            cached_metrics: HashMap::new(),
            cached_node_alloc: HashMap::new(),
            cached_workload_pods: Vec::new(),
            col_widths: saved_col_widths,
            hidden_cols: saved_hidden_cols.into_iter().collect(),
            col_menu_open: false,
            metrics_interval,
            dragging_col: None,
            pending_col_widths_emit: None,
            pending_hidden_cols_emit: None,
            pending_sort_emit: None,
            pending_toast_emit: None,
            errors: HashMap::new(),
            abort_handles: Vec::new(),
            scroll_handle: UniformListScrollHandle::new(),
            hscroll: ScrollHandle::new(),
            hscroll_drag: None,
            focus_handle: cx.focus_handle(),
            _watch_task: None,
            _metrics_task: None,
            _manual_metrics_task: None,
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

    pub fn is_dragging_col(&self) -> bool {
        self.dragging_col.is_some()
    }

    pub fn handle_window_col_resize_move(&mut self, x: f32, cx: &mut Context<Self>) {
        if let Some(ref drag) = self.dragging_col {
            let new_w = (drag.start_w + (x - drag.start_x)).clamp(56.0, 900.0);
            self.col_widths.insert(drag.title.clone(), new_w);
            cx.notify();
        }
    }

    pub fn end_col_resize(&mut self, cx: &mut Context<Self>) {
        if self.dragging_col.take().is_some() {
            self.pending_col_widths_emit = Some(self.col_widths.clone());
            cx.notify();
        }
    }

    fn effective_col_width(&self, title: &str, default_w: f32) -> f32 {
        self.col_widths.get(title).copied().unwrap_or(default_w)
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

    fn is_workload_kind(kind: &str) -> bool {
        matches!(kind, "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Rollout")
    }

    /// Exact Aptakube `h_` list of resource kinds that display live metrics and the Refresh Metrics button.
    pub fn supports_metrics(kind: &str) -> bool {
        matches!(
            kind,
            "Node" | "Pod" | "Deployment" | "ReplicaSet" | "StatefulSet" | "DaemonSet" | "Rollout"
        )
    }

    pub fn set_metrics_interval(&mut self, interval: MetricsRefreshInterval, cx: &mut Context<Self>) {
        if self.metrics_interval != interval {
            self.metrics_interval = interval;
            if Self::supports_metrics(&self.spec.kind) {
                self.restart_watch(cx);
            }
        }
    }

    /// 1:1 Aptakube `b_` manual metrics refresh: bypasses TTL cache and reports success / partial / failure toast.
    pub fn refresh_metrics_manual(&mut self, cx: &mut Context<Self>) {
        if !Self::supports_metrics(&self.spec.kind) || self.contexts.is_empty() {
            return;
        }
        let is_node = self.spec.kind == "Node";
        let pool_m = self.pool.clone();
        let ctxs_m = self.contexts.clone();
        let (tx, rx) = async_channel::bounded(1);

        runtime::spawn(async move {
            let store = pool_m.store().clone();
            let mut all = HashMap::new();
            let mut succeeded = Vec::new();
            let mut failed = Vec::new();
            for c in &ctxs_m {
                if is_node {
                    match store.fetch_node_metrics_cached_result(&pool_m, c, Duration::ZERO).await {
                        Ok(m) => {
                            succeeded.push(c.clone());
                            for (k, v) in m {
                                all.insert((c.clone(), k), (v.cpu_m, v.mem_bytes));
                            }
                        }
                        Err(_) => failed.push(c.clone()),
                    }
                } else {
                    match store.fetch_pod_metrics_cached_result(&pool_m, c, Duration::ZERO).await {
                        Ok(m) => {
                            succeeded.push(c.clone());
                            for (k, v) in m {
                                all.insert((c.clone(), k), (v.cpu_m, v.mem_bytes));
                            }
                        }
                        Err(_) => failed.push(c.clone()),
                    }
                }
            }
            let _ = tx.send((all, succeeded, failed)).await;
        });

        self._manual_metrics_task = Some(cx.spawn(async move |this, cx| {
            if let Ok((metrics, succeeded, failed)) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    if !succeeded.is_empty() {
                        for (k, v) in metrics {
                            this.cached_metrics.insert(k, v);
                        }
                        let uids: Vec<String> = this.items_by_uid.keys().cloned().collect();
                        for uid in uids {
                            if let Some(mut item) = this.items_by_uid.remove(&uid) {
                                this.apply_cached_metric(&mut item);
                                this.items_by_uid.insert(uid, item);
                            }
                        }
                        this.rebuild_filtered();
                    }
                    let toast = if failed.is_empty() {
                        (
                            "Refresh Metrics".to_string(),
                            Some("Metrics were refreshed successfully.".to_string()),
                            false,
                        )
                    } else if !succeeded.is_empty() {
                        (
                            "Refresh Metrics Partially Completed".to_string(),
                            Some(format!(
                                "Metrics were refreshed for {} cluster{}, but not for {}. Is metrics-server or prometheus-adapter running?",
                                succeeded.len(),
                                if succeeded.len() == 1 { "" } else { "s" },
                                failed.join(", "),
                            )),
                            true,
                        )
                    } else {
                        (
                            "Refresh Metrics Failed".to_string(),
                            Some("Is metrics-server or prometheus-adapter running?".to_string()),
                            true,
                        )
                    };
                    this.pending_toast_emit = Some(toast);
                    cx.notify();
                });
            }
        }));
    }

    fn apply_cached_metric(&self, item: &mut ResourceItem) {
        if matches!(item.kind.as_str(), "Pod" | "Node") {
            let key = Self::metric_key(item);
            if let Some(&(cpu, mem)) = self.cached_metrics.get(&key) {
                item.apply_metrics(Some(cpu), Some(mem));
            }
            if item.kind == "Node" {
                if let Some(&(pods, ds_pods, cpu_req, mem_req)) = self.cached_node_alloc.get(&key) {
                    item.apply_node_allocation(pods, ds_pods, cpu_req, mem_req);
                }
            }
        } else if Self::is_workload_kind(&item.kind) {
            let mut sum_cpu = 0.0;
            let mut sum_mem = 0u64;
            let mut matched_any = false;
            for pod in &self.cached_workload_pods {
                let phase = pod.raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("");
                if phase == "Failed" || phase == "Succeeded" {
                    continue;
                }
                if workload_selector_matches(item, pod) {
                    let pkey = Self::metric_key(pod);
                    if let Some(&(cpu, mem)) = self.cached_metrics.get(&pkey) {
                        sum_cpu += cpu;
                        sum_mem = sum_mem.saturating_add(mem);
                        matched_any = true;
                    }
                }
            }
            if matched_any {
                item.apply_metrics(Some(sum_cpu), Some(sum_mem));
            }
        }
    }

    fn compute_node_alloc(pods: &[ResourceItem]) -> HashMap<(String, String), (usize, usize, f64, u64)> {
        let mut node_alloc: HashMap<(String, String), (usize, usize, f64, u64)> = HashMap::new();
        for p in pods {
            let phase = p.raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("");
            if phase == "Failed" || phase == "Succeeded" {
                continue;
            }
            if let Some(nn) = p.raw.pointer("/spec/nodeName").and_then(|v| v.as_str()) {
                let is_ds = p.owner_refs.iter().any(|o| o.kind == "DaemonSet");
                let entry = node_alloc
                    .entry((p.context.clone(), nn.to_string()))
                    .or_insert((0, 0, 0.0, 0));
                entry.0 += 1;
                if is_ds {
                    entry.1 += 1;
                }
                entry.2 += p.cpu_req_m.unwrap_or(0.0);
                entry.3 += p.mem_req_bytes.unwrap_or(0);
            }
        }
        node_alloc
    }

    pub fn restart_watch(&mut self, cx: &mut Context<Self>) {
        self.start_watch_inner(false, cx);
    }

    pub fn force_resync_watch(&mut self, cx: &mut Context<Self>) {
        self.start_watch_inner(true, cx);
    }

    fn start_watch_inner(&mut self, force_resync: bool, cx: &mut Context<Self>) {
        for h in self.abort_handles.drain(..) {
            h.abort();
        }
        self._watch_task = None;
        self._metrics_task = None;
        self.selected_uids.clear();
        self.focused_idx = None;
        self.errors.clear();

        let store = self.pool.store().clone();
        let is_pod = self.spec.kind == "Pod";
        let is_node = self.spec.kind == "Node";
        let is_workload = Self::is_workload_kind(&self.spec.kind);
        let pod_spec = find_spec_by_path("v1/Pod", &[]);

        // 0ms Instant Hydration from shared ResourceStore & MetricsCache
        self.cached_metrics.clear();
        for c in &self.contexts {
            if is_node {
                if let Some(nm) = store.peek_node_metrics(c) {
                    for (k, v) in nm {
                        self.cached_metrics.insert((c.clone(), k), (v.cpu_m, v.mem_bytes));
                    }
                }
            } else if is_pod || is_workload {
                if let Some(pm) = store.peek_pod_metrics(c) {
                    for (k, v) in pm {
                        self.cached_metrics.insert((c.clone(), k), (v.cpu_m, v.mem_bytes));
                    }
                }
            }
        }
        if is_node || is_workload {
            let mut cached_pods = Vec::new();
            if let Some(ref ps) = pod_spec {
                let pod_nss: &[String] = if is_node { &[] } else { &self.namespaces };
                for c in &self.contexts {
                    if let Some(items) = store.query(c, pod_nss, ps) {
                        cached_pods.extend(items);
                    }
                }
            }
            if is_node {
                self.cached_node_alloc = Self::compute_node_alloc(&cached_pods);
            } else {
                self.cached_workload_pods = cached_pods;
            }
        }

        self.items_by_uid.clear();
        let mut hydrated_any = false;
        for c in &self.contexts {
            if let Some(items) = store.query(c, &self.namespaces, &self.spec) {
                hydrated_any = true;
                for mut it in items {
                    self.apply_cached_metric(&mut it);
                    self.items_by_uid.insert(it.uid.clone(), it);
                }
            }
        }
        self.loading = !self.contexts.is_empty() && !hydrated_any;
        self.rebuild_filtered();
        cx.notify();

        if self.contexts.is_empty() {
            return;
        }

        // Subscribe to shared, deduplicated Watch streams (with 60s grace TTL on drop)
        let pool = self.pool.clone();
        let ctxs = self.contexts.clone();
        let nss = self.namespaces.clone();
        let spec = self.spec.clone();
        let (tx, rx) = async_channel::bounded::<(Vec<ResourceItem>, Option<Vec<ResourceItem>>, HashMap<String, String>, bool)>(4);

        let watch_handle = runtime::spawn(async move {
            let store = pool.store().clone();
            let mut main_subs: Vec<WatchSubscription> = ctxs
                .iter()
                .map(|c| {
                    if force_resync {
                        store.force_resync(&pool, c, &nss, &spec)
                    } else {
                        store.subscribe(&pool, c, &nss, &spec)
                    }
                })
                .collect();

            // Also subscribe to shared v1/Pod Watch for Node allocation & Workload live metrics
            let mut pod_subs: Vec<WatchSubscription> = if (is_node || is_workload) && pod_spec.is_some() {
                let ps = pod_spec.as_ref().unwrap();
                let pod_nss: &[String] = if is_node { &[] } else { &nss };
                ctxs.iter()
                    .map(|c| store.subscribe(&pool, c, pod_nss, ps))
                    .collect()
            } else {
                Vec::new()
            };

            let collect_and_send = |main_subs: &[WatchSubscription], pod_subs: &[WatchSubscription]| {
                let mut items = Vec::new();
                let mut errors = HashMap::new();
                let mut any_loading = false;
                for s in main_subs {
                    items.extend(s.items(&nss, spec.namespaced));
                    let st = s.status();
                    if st.loading {
                        any_loading = true;
                    }
                    if let Some(err) = st.error {
                        errors.insert(s.context().to_string(), err);
                    }
                }
                let pods = if !pod_subs.is_empty() {
                    let pod_nss: &[String] = if is_node { &[] } else { &nss };
                    let mut all_p = Vec::new();
                    for ps in pod_subs {
                        all_p.extend(ps.items(pod_nss, true));
                    }
                    Some(all_p)
                } else {
                    None
                };
                let is_loading = any_loading && items.is_empty();
                (items, pods, errors, is_loading)
            };

            // Initial sync right after subscribing
            let payload = collect_and_send(&main_subs, &pod_subs);
            if tx.send(payload).await.is_err() {
                return;
            }

            loop {
                let changed = if pod_subs.is_empty() {
                    wait_any_change(&mut main_subs).await
                } else {
                    tokio::select! {
                        ok = wait_any_change(&mut main_subs) => ok,
                        ok = wait_any_change(&mut pod_subs) => ok,
                    }
                };
                if !changed {
                    break;
                }
                let payload = collect_and_send(&main_subs, &pod_subs);
                if tx.send(payload).await.is_err() {
                    break;
                }
            }
        });
        self.abort_handles.push(watch_handle.abort_handle());

        self._watch_task = Some(cx.spawn(async move |this, cx| {
            while let Ok((items, maybe_pods, errors, loading)) = rx.recv().await {
                let res = this.update(cx, |this, cx| {
                    if let Some(pods) = maybe_pods {
                        if is_node {
                            this.cached_node_alloc = Self::compute_node_alloc(&pods);
                        } else if is_workload {
                            this.cached_workload_pods = pods;
                        }
                    }
                    this.items_by_uid.clear();
                    for mut it in items {
                        this.apply_cached_metric(&mut it);
                        this.items_by_uid.insert(it.uid.clone(), it);
                    }
                    this.errors = errors;
                    this.loading = loading;
                    this.selected_uids.retain(|u| this.items_by_uid.contains_key(u));
                    this.rebuild_filtered();
                    cx.notify();
                });
                if res.is_err() {
                    break;
                }
            }
        }));

        if (is_pod || is_node || is_workload) && self.metrics_interval.duration().is_some() {
            let poll_dur = self.metrics_interval.duration().unwrap();
            let pool_m = self.pool.clone();
            let ctxs_m = self.contexts.clone();
            let (mtx, mrx) = async_channel::bounded(4);
            let m_handle = runtime::spawn(async move {
                let store = pool_m.store().clone();
                let mut first = true;
                loop {
                    let max_age = if first && !force_resync {
                        poll_dur.min(Duration::from_secs(10))
                    } else {
                        Duration::ZERO
                    };
                    first = false;
                    let mut all = HashMap::new();
                    for c in &ctxs_m {
                        if is_node {
                            let m = store.fetch_node_metrics_cached(&pool_m, c, max_age).await;
                            for (k, v) in m {
                                all.insert((c.clone(), k), (v.cpu_m, v.mem_bytes));
                            }
                        } else {
                            let m = store.fetch_pod_metrics_cached(&pool_m, c, max_age).await;
                            for (k, v) in m {
                                all.insert((c.clone(), k), (v.cpu_m, v.mem_bytes));
                            }
                        }
                    }
                    if mtx.send(all).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(poll_dur).await;
                }
            });
            self.abort_handles.push(m_handle.abort_handle());
            self._metrics_task = Some(cx.spawn(async move |this, cx| {
                while let Ok(metrics) = mrx.recv().await {
                    let ok = this.update(cx, |this, cx| {
                        this.cached_metrics = metrics;
                        let uids: Vec<String> = this.items_by_uid.keys().cloned().collect();
                        for uid in uids {
                            if let Some(mut item) = this.items_by_uid.remove(&uid) {
                                this.apply_cached_metric(&mut item);
                                this.items_by_uid.insert(uid, item);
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
                if self.col_menu_open {
                    self.col_menu_open = false;
                } else if self.row_menu.is_some() {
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

    #[allow(clippy::too_many_arguments)]
    pub fn render_view(
        &mut self,
        multi_cluster: bool,
        sidebar_width: f32,
        top_offset: f32,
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
        if let Some(widths) = self.pending_col_widths_emit.take() {
            let oa = on_action.clone();
            let path = self.spec.path.clone();
            window.defer(cx, move |w, cx| {
                oa(ListAction::ColumnWidthsChanged { path, widths }, w, cx);
            });
        }
        if let Some(hidden) = self.pending_hidden_cols_emit.take() {
            let oa = on_action.clone();
            let path = self.spec.path.clone();
            window.defer(cx, move |w, cx| {
                oa(ListAction::HiddenColumnsChanged { path, hidden }, w, cx);
            });
        }
        if let Some((column, ascending)) = self.pending_sort_emit.take() {
            let oa = on_action.clone();
            let path = self.spec.path.clone();
            window.defer(cx, move |w, cx| {
                oa(ListAction::SortChanged { path, column, ascending }, w, cx);
            });
        }
        if let Some((title, message, is_error)) = self.pending_toast_emit.take() {
            let oa = on_action.clone();
            window.defer(cx, move |w, cx| {
                oa(ListAction::Toast { title, message, is_error }, w, cx);
            });
        }

        // Auto-hide Namespace column when single namespace selected, and respect Column Settings hidden toggles
        let hide_ns_col = self.spec.namespaced && self.namespaces.len() == 1;
        let all_cols = self.spec.columns();
        let visible_cols: Vec<(usize, _, f32)> = all_cols
            .iter()
            .cloned()
            .enumerate()
            .filter(|(_, c)| {
                !(hide_ns_col && c.title == "Namespace")
                    && (c.title == "Name" || !self.hidden_cols.contains(c.title))
            })
            .map(|(idx, c)| {
                let w = self.effective_col_width(c.title, c.width);
                (idx, c, w)
            })
            .collect();
        let ctx_col_w = self.effective_col_width("Context", 140.0);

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

        let oa_perm = on_action.clone();
        let oa_key = on_action.clone();
        let show_refresh_metrics = Self::supports_metrics(&self.spec.kind);
        let permalink = format!(
            "skiff://new_window/explore/{}/{}/{}",
            self.contexts.join(","),
            if self.namespaces.is_empty() {
                "_".to_string()
            } else {
                self.namespaces.join(",")
            },
            self.spec.path
        );

        let has_col_overrides = !self.hidden_cols.is_empty() || !self.col_widths.is_empty();
        let mut col_settings_wrap = div().relative().child(
            btn_ghost("list-tb-columns", theme)
                .size(px(28.0))
                .p_0()
                .when(self.col_menu_open, |el| el.bg(theme.bg_hover))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.col_menu_open = !this.col_menu_open;
                    this.row_menu = None;
                    cx.notify();
                }))
                .child(icon_svg("icons/adjustments-horizontal.svg", 17.0, theme.icon_muted)),
        );

        if self.col_menu_open {
            let mut pop = div()
                .id("list-col-settings-pop")
                .occlude()
                .absolute()
                .top(px(34.0))
                .right_0()
                .w(px(224.0))
                .rounded(px(8.0))
                .bg(theme.bg_default)
                .border_1()
                .border_color(theme.border_default)
                .shadow_lg()
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(4.0))
                        .text_size(px(11.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_subtle)
                        .child("Columns"),
                );

            let mut col_list = div().w_full().flex().flex_col().gap(px(1.0));
            for (ci, col) in all_cols.iter().enumerate() {
                if hide_ns_col && col.title == "Namespace" {
                    continue;
                }
                let is_locked_name = col.title == "Name";
                let is_vis = is_locked_name || !self.hidden_cols.contains(col.title);
                let title_str = col.title.to_string();
                col_list = col_list.child(
                    div()
                        .id(("col-vis-opt", ci))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(6.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .when(!is_locked_name, |el| {
                            el.hover(|s| s.bg(theme.bg_hover))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if !this.hidden_cols.remove(&title_str) {
                                        this.hidden_cols.insert(title_str.clone());
                                    }
                                    let mut hidden: Vec<String> = this.hidden_cols.iter().cloned().collect();
                                    hidden.sort();
                                    this.pending_hidden_cols_emit = Some(hidden);
                                    cx.notify();
                                }))
                        })
                        .child(
                            div()
                                .size(px(14.0))
                                .rounded(px(3.5))
                                .border_1()
                                .border_color(if is_vis {
                                    if is_locked_name { theme.border_strong } else { theme.brand_500 }
                                } else {
                                    theme.border_strong
                                })
                                .bg(if is_vis {
                                    if is_locked_name { theme.bg_muted } else { theme.brand_600 }
                                } else {
                                    theme.transparent()
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .when(is_vis, |el| {
                                    el.child(icon_svg(
                                        "icons/check.svg",
                                        9.5,
                                        if is_locked_name { theme.icon_muted } else { theme.text_on_color },
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(if is_locked_name { theme.text_subtle } else { theme.text_default })
                                .child(col.title),
                        ),
                );
            }
            pop = pop.child(
                div()
                    .id("list-col-settings-scroll")
                    .max_h(px(280.0))
                    .overflow_y_scroll()
                    .child(col_list),
            );
            if has_col_overrides {
                pop = pop
                    .child(div().h(px(1.0)).my(px(4.0)).bg(theme.border_subtle))
                    .child(
                        div()
                            .id("list-col-reset")
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(theme.bg_hover))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(theme.brand_400)
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.hidden_cols.clear();
                                this.col_widths.clear();
                                this.pending_hidden_cols_emit = Some(Vec::new());
                                this.pending_col_widths_emit = Some(HashMap::new());
                                this.col_menu_open = false;
                                cx.notify();
                            }))
                            .child("Reset to Default"),
                    );
            }
            col_settings_wrap = col_settings_wrap.child(
                deferred(
                    pop.with_animation(
                        "list-col-pop-in",
                        Animation::new(Duration::from_millis(130)).with_easing(ease_out_quint()),
                        |el, t| el.opacity(t).mt(px((1.0 - t) * -4.0)),
                    ),
                )
                .with_priority(2),
            );
        }

        // 1:1 Aptakube top toolbar (`xR`): [NamespacePicker] [Filter... ?] [● N Kind] ... [Compare/Delete] [Columns | RefreshMetrics? | Permalink]
        let toolbar = window_header_bar(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(48.0))
                .px(px(10.0))
                .flex_shrink_0(),
        )
            .when(self.spec.namespaced, |el| el.child(self.ns_picker.clone()))
            .child(
                no_window_drag(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .w(px(240.0))
                        .h(px(32.0))
                        .px(px(10.0))
                        .rounded(px(4.0))
                        .bg(theme.bg_default)
                        .border_1()
                        .border_color(theme.border_default),
                )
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
                                .child(icon_svg("icons/x.svg", 13.0, theme.icon_muted)),
                        )
                    })
                    .when(self.filter_query.is_empty(), |el| {
                        el.child(
                            div()
                                .size(px(16.0))
                                .rounded_full()
                                .border_1()
                                .border_color(theme.border_strong)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(10.0))
                                .text_color(theme.text_subtle)
                                .child("?"),
                        )
                    }),
            )
            .child(
                no_window_drag(
                    div()
                        .id("list-status-reconnect")
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(6.0))
                        .py(px(4.0))
                        .rounded(px(5.0))
                        .hover(|s| s.bg(theme.bg_hover))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.force_resync_watch(cx)))
                        .child(status_dot(dot_sev, 7.5, theme))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .text_color(theme.text_default)
                                .whitespace_nowrap()
                                .child(status_label),
                        ),
                ),
            )
            .child(div().flex_1())
            .when(sel_count == 2, |el| {
                let oa_cmp = on_action.clone();
                let sp = self.spec.clone();
                let picked: Vec<CompareTarget> = self
                    .filtered_uids
                    .iter()
                    .filter(|u| self.selected_uids.contains(*u))
                    .filter_map(|u| self.items_by_uid.get(u))
                    .take(2)
                    .map(|item| CompareTarget {
                        context: item.context.clone(),
                        namespace: item.namespace.clone(),
                        name: item.name.clone(),
                        spec: sp.clone(),
                    })
                    .collect();
                if picked.len() == 2 {
                    let l = picked[0].clone();
                    let r = picked[1].clone();
                    el.child(
                        btn_outline("list-compare", "Compare", theme)
                            .h(px(30.0))
                            .px(px(10.0))
                            .text_size(px(12.5))
                            .on_click(cx.listener(move |_, _, w, cx| {
                                oa_cmp(ListAction::Compare(l.clone(), r.clone()), w, cx);
                            })),
                    )
                } else {
                    el
                }
            })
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
                            .h(px(30.0))
                            .px(px(10.0))
                            .text_size(px(12.5))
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
                    .child(col_settings_wrap)
                    .when(show_refresh_metrics, |el| {
                        el.child(
                            btn_refresh_metrics("list-tb-refresh-metrics", theme)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_metrics_manual(cx);
                                })),
                        )
                    })
                    .child(
                        btn_copy_permalink("list-tb-permalink", theme).on_click(cx.listener(
                            move |_, _, w, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(permalink.clone()));
                                oa_perm(
                                    ListAction::Toast {
                                        title: "Permalink copied to clipboard".into(),
                                        message: None,
                                        is_error: false,
                                    },
                                    w,
                                    cx,
                                );
                            },
                        )),
                    ),
            );

        let total_table_w: f32 = visible_cols.iter().map(|(_, _, w)| *w).sum::<f32>()
            + if multi_cluster { ctx_col_w } else { 0.0 }
            + 24.0;

        // Table Header (Aptakube `.table thead`: text-base 14px, font-normal, border-b border-default)
        let mut header_row = div()
            .flex()
            .items_center()
            .h(px(36.0))
            .px(px(10.0))
            .bg(theme.bg_default)
            .border_b_1()
            .border_color(theme.border_default)
            .flex_shrink_0()
            .text_size(px(14.0))
            .font_weight(gpui::FontWeight::NORMAL)
            .text_color(theme.text_subtle);

        if multi_cluster {
            let is_drag_ctx = self.dragging_col.as_ref().map(|d| d.title == "Context").unwrap_or(false);
            header_row = header_row.child(
                div()
                    .relative()
                    .h_full()
                    .w(px(ctx_col_w))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .pr(px(10.0))
                    .child("Context")
                    .child(
                        div()
                            .id("col-resize-context")
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right(px(0.0))
                            .w(px(7.0))
                            .flex()
                            .justify_center()
                            .cursor(CursorStyle::ResizeLeftRight)
                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if ev.click_count >= 2 {
                                    this.dragging_col = None;
                                    this.col_widths.remove("Context");
                                    this.pending_col_widths_emit = Some(this.col_widths.clone());
                                    cx.notify();
                                } else {
                                    this.dragging_col = Some(DraggingCol {
                                        title: "Context".to_string(),
                                        start_x: f32::from(ev.position.x),
                                        start_w: ctx_col_w,
                                    });
                                    cx.notify();
                                }
                            }))
                            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                                if this.is_dragging_col() {
                                    this.end_col_resize(cx);
                                }
                            }))
                            .child(
                                div()
                                    .w(px(2.0))
                                    .h_full()
                                    .bg(if is_drag_ctx { theme.brand_500 } else { theme.transparent() })
                                    .hover(|s| s.bg(theme.brand_500)),
                            ),
                    ),
            );
        }

        for (col_idx, col, col_w) in &visible_cols {
            let ci = *col_idx;
            let cw = *col_w;
            let col_title_str = col.title.to_string();
            let is_sorted = self.sort_col == ci;
            let is_drag = self
                .dragging_col
                .as_ref()
                .map(|d| d.title == col.title)
                .unwrap_or(false);
            let arrow = if is_sorted {
                if self.sort_asc { " ↑" } else { " ↓" }
            } else {
                ""
            };
            let mut label_el = div()
                .id(("list-col-hdr", ci))
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .pr(px(10.0))
                .cursor_pointer()
                .hover(|s| s.text_color(theme.text_default))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.sort_col == ci {
                        this.sort_asc = !this.sort_asc;
                    } else {
                        this.sort_col = ci;
                        this.sort_asc = true;
                    }
                    this.pending_sort_emit = Some((this.sort_col, this.sort_asc));
                    this.rebuild_filtered();
                    cx.notify();
                }));
            if col.right_align {
                label_el = label_el.justify_end();
            }

            let cell = div()
                .relative()
                .h_full()
                .w(px(cw))
                .flex_shrink_0()
                .flex()
                .items_center()
                .child(label_el.child(format!("{}{arrow}", col.title)))
                .child(
                    div()
                        .id(("col-resize", ci))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right(px(0.0))
                        .w(px(7.0))
                        .flex()
                        .justify_center()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if ev.click_count >= 2 {
                                this.dragging_col = None;
                                this.col_widths.remove(&col_title_str);
                                this.pending_col_widths_emit = Some(this.col_widths.clone());
                                cx.notify();
                            } else {
                                this.dragging_col = Some(DraggingCol {
                                    title: col_title_str.clone(),
                                    start_x: f32::from(ev.position.x),
                                    start_w: cw,
                                });
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                            if this.is_dragging_col() {
                                this.end_col_resize(cx);
                            }
                        }))
                        .child(
                            div()
                                .w(px(2.0))
                                .h_full()
                                .bg(if is_drag { theme.brand_500 } else { theme.transparent() })
                                .hover(|s| s.bg(theme.brand_500)),
                        ),
                );
            header_row = header_row.child(cell);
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
            let mut ulist = uniform_list(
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
                            .h(px(36.0))
                            .px(px(10.0))
                            .bg(if is_selected {
                                theme_copy.brand_subtle
                            } else {
                                theme_copy.bg_default
                            })
                            .when(is_selected, |el| {
                                el.border_2()
                                    .border_color(theme_copy.border_focus)
                            })
                            .when(!is_selected, |el| {
                                el.border_b_1()
                                    .border_color(if is_focused {
                                        theme_copy.border_focus.opacity(0.7)
                                    } else {
                                        theme_copy.border_default
                                    })
                            })
                            .hover(|s| {
                                if is_selected { s } else { s.bg(theme_copy.bg_muted) }
                            })
                            .cursor_default()
                            .text_size(px(14.0))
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
                                    .w(px(ctx_col_w))
                                    .flex_shrink_0()
                                    .pr(px(8.0))
                                    .child(context_pill(&item.context, None, &theme_copy)),
                            );
                        }

                        for (c_idx, col_def, col_w) in &vis_clone {
                            let val = item.columns.get(*c_idx).map(|s| s.as_str()).unwrap_or("-");
                            let mut cell = div()
                                .w(px(*col_w))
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

                            if col_def.title == "Name" {
                                // Aptakube GP link: blue brand_400 link on every row, underline on hover
                                let oa_nm = oa_row.clone();
                                let (cn, nsn, nn, spn) = (item.context.clone(), item.namespace.clone(), item.name.clone(), spec_clone.clone());
                                cell = cell
                                    .flex()
                                    .items_center()
                                    .text_color(theme_copy.brand_400)
                                    .child(
                                        div()
                                            .id(("res-name-link", row_idx))
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .cursor_pointer()
                                            .hover(|s| s.underline())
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
                            } else if spec_clone.kind == "Pod" && col_def.title == "Node" && val != "-" {
                                let oa_nd = oa_row.clone();
                                let cn = item.context.clone();
                                let node_name = val.to_string();
                                cell = cell
                                    .flex()
                                    .items_center()
                                    .text_color(theme_copy.brand_400)
                                    .child(
                                        div()
                                            .id(("res-node-link", row_idx))
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .cursor_pointer()
                                            .hover(|s| s.underline())
                                            .on_click(cx.listener(move |_, ev: &gpui::ClickEvent, w, cx| {
                                                cx.stop_propagation();
                                                if let Some(nspec) = find_spec_by_path("v1/Node", &[]) {
                                                    oa_nd(
                                                        ListAction::OpenDetail {
                                                            context: cn.clone(),
                                                            namespace: None,
                                                            name: node_name.clone(),
                                                            spec: nspec,
                                                            subtab: DetailSubTab::Overview,
                                                            new_tab: crate::theme::is_primary_modifier(&ev.modifiers()),
                                                        },
                                                        w,
                                                        cx,
                                                    );
                                                }
                                            }))
                                            .child(val.to_string()),
                                    );
                            } else if col_def.title == "Ready" {
                                let ready_col = if let Some((cur, target)) = parse_ratio(val) {
                                    if target == 0 {
                                        theme_copy.text_subtle
                                    } else if cur >= target {
                                        theme_copy.success_text
                                    } else if cur > 0 {
                                        theme_copy.warning_text
                                    } else {
                                        theme_copy.danger_text
                                    }
                                } else {
                                    theme_copy.text_default
                                };
                                cell = cell.text_color(ready_col).child(val.to_string());
                            } else if spec_clone.kind == "Pod" && col_def.title == "Restarts" {
                                let r_col = if item.restarts >= 5 {
                                    theme_copy.danger_text
                                } else if item.restarts > 0 {
                                    theme_copy.warning_text
                                } else {
                                    theme_copy.text_default
                                };
                                cell = cell.text_color(r_col).child(val.to_string());
                            } else if spec_clone.kind == "Pod" && col_def.title == "Last Restart" {
                                let lr_col = if val == "-" {
                                    theme_copy.text_subtle
                                } else {
                                    theme_copy.warning_text
                                };
                                cell = cell.text_color(lr_col).child(val.to_string());
                            } else if (spec_clone.kind == "Pod" || Self::is_workload_kind(&spec_clone.kind))
                                && matches!(col_def.title, "CPU Usage" | "Memory Usage")
                            {
                                let is_cpu = col_def.title == "CPU Usage";
                                cell = cell.pr(px(14.0)).child(render_workload_usage_cell(
                                    is_cpu,
                                    if is_cpu { item.cpu_usage_m } else { item.mem_usage_bytes.map(|b| b as f64) },
                                    if is_cpu { item.cpu_req_m } else { item.mem_req_bytes.map(|b| b as f64) },
                                    if is_cpu { item.cpu_lim_m } else { item.mem_lim_bytes.map(|b| b as f64) },
                                    &theme_copy,
                                ));
                            } else if spec_clone.kind == "Node" && col_def.title == "Pods" {
                                if let Some(pods_cnt) = item.node_pods_count {
                                    let ds = item.node_ds_pods_count.unwrap_or(0);
                                    cell = cell
                                        .flex()
                                        .items_baseline()
                                        .gap(px(3.0))
                                        .child(div().text_color(theme_copy.text_default).child(pods_cnt.to_string()))
                                        .when(ds > 0, |el| {
                                            el.child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme_copy.text_subtle)
                                                    .child(format!("({ds} ds)")),
                                            )
                                        });
                                } else {
                                    cell = cell.text_color(theme_copy.text_subtle).child("–");
                                }
                            } else if spec_clone.kind == "Node"
                                && matches!(
                                    col_def.title,
                                    "CPU Usage" | "CPU Allocation" | "Memory Usage" | "Memory Allocation"
                                )
                            {
                                let (value_el, ratio, req_ratio, bar_color) = match col_def.title {
                                    "CPU Usage" => {
                                        let r = match (item.cpu_usage_m, item.cpu_lim_m) {
                                            (Some(u), Some(c)) if c > 0.0 => (u / c) as f32,
                                            _ => 0.0,
                                        };
                                        let req_r = match (item.cpu_req_m, item.cpu_lim_m) {
                                            (Some(rq), Some(c)) if c > 0.0 => Some((rq / c) as f32),
                                            _ => None,
                                        };
                                        let col_c = if r > 0.95 {
                                            theme_copy.danger_icon
                                        } else if r > 0.90 {
                                            theme_copy.warning_icon
                                        } else {
                                            theme_copy.dataviz_cpu
                                        };
                                        let v_el = match item.cpu_usage_m {
                                            Some(u) => {
                                                let (n, un) = format_cpu_parts(u);
                                                render_unit_value(n, un, &theme_copy)
                                            }
                                            None => div().text_color(theme_copy.text_subtle).child("–"),
                                        };
                                        (v_el, r, req_r, col_c)
                                    }
                                    "CPU Allocation" => {
                                        let r = match (item.cpu_req_m, item.cpu_lim_m) {
                                            (Some(u), Some(c)) if c > 0.0 => (u / c) as f32,
                                            _ => 0.0,
                                        };
                                        let v_el = match (item.cpu_req_m, item.cpu_lim_m) {
                                            (Some(u), Some(c)) if c > 0.0 => {
                                                let pct = ((u / c) * 100.0).round().min(999.0) as i64;
                                                render_unit_value(pct.to_string(), "%", &theme_copy)
                                            }
                                            _ => div().text_color(theme_copy.text_subtle).child("–"),
                                        };
                                        (v_el, r, None, theme_copy.text_muted)
                                    }
                                    "Memory Usage" => {
                                        let r = match (item.mem_usage_bytes, item.mem_lim_bytes) {
                                            (Some(u), Some(c)) if c > 0 => (u as f64 / c as f64) as f32,
                                            _ => 0.0,
                                        };
                                        let req_r = match (item.mem_req_bytes, item.mem_lim_bytes) {
                                            (Some(rq), Some(c)) if c > 0 => Some((rq as f64 / c as f64) as f32),
                                            _ => None,
                                        };
                                        let col_c = if r > 0.95 {
                                            theme_copy.danger_icon
                                        } else if r > 0.90 {
                                            theme_copy.warning_icon
                                        } else {
                                            theme_copy.dataviz_memory
                                        };
                                        let v_el = match item.mem_usage_bytes {
                                            Some(b) => {
                                                let (n, un) = format_bytes_parts(b);
                                                render_unit_value(n, un, &theme_copy)
                                            }
                                            None => div().text_color(theme_copy.text_subtle).child("–"),
                                        };
                                        (v_el, r, req_r, col_c)
                                    }
                                    _ => {
                                        let r = match (item.mem_req_bytes, item.mem_lim_bytes) {
                                            (Some(u), Some(c)) if c > 0 => (u as f64 / c as f64) as f32,
                                            _ => 0.0,
                                        };
                                        let v_el = match (item.mem_req_bytes, item.mem_lim_bytes) {
                                            (Some(u), Some(c)) if c > 0 => {
                                                let pct = ((u as f64 / c as f64) * 100.0).round().min(999.0) as i64;
                                                render_unit_value(pct.to_string(), "%", &theme_copy)
                                            }
                                            _ => div().text_color(theme_copy.text_subtle).child("–"),
                                        };
                                        (v_el, r, None, theme_copy.text_muted)
                                    }
                                };
                                let clamped = ratio.clamp(0.0, 1.0);
                                cell = cell
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .pr(px(14.0))
                                    .child(div().min_w(px(48.0)).flex_shrink_0().child(value_el))
                                    .child(
                                        div()
                                            .relative()
                                            .flex_1()
                                            .h(px(8.0))
                                            .rounded(px(2.0))
                                            .bg(theme_copy.bg_muted)
                                            .child(
                                                div()
                                                    .h_full()
                                                    .rounded(px(2.0))
                                                    .bg(bar_color)
                                                    .w(gpui::relative(clamped)),
                                            )
                                            .when_some(req_ratio.filter(|&rr| rr > 0.0 && rr <= 1.0), |el, rr| {
                                                el.child(
                                                    div()
                                                        .absolute()
                                                        .top(px(-1.5))
                                                        .bottom(px(-1.5))
                                                        .left(gpui::relative(rr.clamp(0.0, 1.0)))
                                                        .w(px(1.5))
                                                        .bg(theme_copy.icon_muted),
                                                )
                                            }),
                                    );
                            } else if col_def.title == "Status"
                                || (spec_clone.kind == "Event" && matches!(col_def.title, "Type" | "Reason") && item.severity == StatusSeverity::Warning)
                            {
                                let (_, _, status_color, _) = theme_copy.severity_colors(item.severity);
                                cell = cell.text_color(status_color).child(val.to_string());
                            } else if val == "-" {
                                cell = cell.text_color(theme_copy.text_subtle).child("-");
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
            .track_scroll(&self.scroll_handle);
            ulist.style().restrict_scroll_to_axis = Some(true);
            ulist.into_any_element()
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

        let h_bounds = self.hscroll.bounds();
        let h_view_w = if f32::from(h_bounds.size.width) > 0.0 {
            f32::from(h_bounds.size.width)
        } else {
            (f32::from(vp.width) - sidebar_width).max(320.0)
        };
        let h_max_x = if f32::from(h_bounds.size.width) > 0.0 {
            f32::from(self.hscroll.max_offset().x)
        } else {
            (total_table_w - h_view_w).max(0.0)
        };
        let h_cur_x = (-f32::from(self.hscroll.offset().x)).clamp(0.0, h_max_x.max(0.0));
        let show_hbar = h_max_x > 1.0;
        let h_total_w = (h_view_w + h_max_x).max(1.0);
        let h_thumb_frac = (h_view_w / h_total_w).clamp(0.12, 1.0);
        let h_left_frac = if h_max_x > 0.0 {
            (h_cur_x / h_max_x).clamp(0.0, 1.0) * (1.0 - h_thumb_frac)
        } else {
            0.0
        };
        let h_wheel = self.hscroll.clone();
        let h_bar = self.hscroll.clone();

        div()
            .id("res-list-root")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(theme.bg_default)
            .track_focus(&self.focus_handle)
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if let Some((start_x, start_scroll_x, max_x, track_w)) = this.hscroll_drag {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.hscroll_drag = None;
                        cx.notify();
                        return;
                    }
                    let dx = f32::from(ev.position.x) - start_x;
                    let new_x = (start_scroll_x + dx * ((track_w + max_x) / track_w.max(1.0)))
                        .clamp(0.0, max_x);
                    this.hscroll.set_offset(point(px(-new_x), px(0.0)));
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.hscroll_drag.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.hscroll_drag.take().is_some() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(move |this, ev, w, cx| {
                this.handle_table_key(ev, w, &oa_key, cx);
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.row_menu.is_some() || this.col_menu_open {
                    this.row_menu = None;
                    this.col_menu_open = false;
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
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.hscroll)
                    .on_scroll(cx.listener(move |_, ev: &gpui::ScrollEvent, window, cx| {
                        if ev.modifiers.shift {
                            let delta = ev.delta.pixel_delta(window.line_height());
                            if delta.x == px(0.0) && delta.y != px(0.0) {
                                let max_ox = f32::from(h_wheel.max_offset().x);
                                if max_ox > 0.5 {
                                    let cur = f32::from(h_wheel.offset().x);
                                    let next = (cur + f32::from(delta.y)).clamp(-max_ox, 0.0);
                                    h_wheel.set_offset(point(px(next), px(0.0)));
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .h_full()
                            .w_full()
                            .min_w(px(total_table_w))
                            .child(header_row)
                            .child(body_el),
                    ),
            )
            .when(show_hbar, |el| {
                let is_dragging = self.hscroll_drag.is_some();
                el.child(
                    div()
                        .id("res-table-hbar")
                        .w_full()
                        .h(px(12.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .flex_shrink_0()
                        .border_t_1()
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            let b = h_bar.bounds();
                            let tw = f32::from(b.size.width).max(1.0);
                            let mx = f32::from(h_bar.max_offset().x).max(0.0);
                            if mx <= 0.5 {
                                return;
                            }
                            let click_x = f32::from(ev.position.x);
                            let rel = ((click_x - f32::from(b.origin.x)) / tw).clamp(0.0, 1.0);
                            let cur = (-f32::from(h_bar.offset().x)).clamp(0.0, mx);
                            let tf = (tw / (tw + mx)).clamp(0.12, 1.0);
                            let lf = (cur / mx) * (1.0 - tf);
                            let target_scroll_x = if rel >= lf && rel <= lf + tf {
                                cur
                            } else {
                                let centered = ((rel - tf * 0.5) / (1.0 - tf).max(0.001)).clamp(0.0, 1.0);
                                let nx = centered * mx;
                                h_bar.set_offset(point(px(-nx), px(0.0)));
                                nx
                            };
                            this.hscroll_drag = Some((click_x, target_scroll_x, mx, tw));
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .h(px(6.0))
                                .rounded_full()
                                .bg(theme.bg_muted.opacity(0.45))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(gpui::relative(h_left_frac))
                                        .w(gpui::relative(h_thumb_frac))
                                        .rounded_full()
                                        .bg(if is_dragging {
                                            theme.icon_default
                                        } else {
                                            theme.border_strong
                                        }),
                                ),
                        ),
                )
            })
            .when_some(menu_el, |el, m| el.child(m))
    }
}

/// Renders Aptakube's `a_` + `Ng` CPU/Memory Usage cell:
/// - No live metrics -> `–`
/// - Metrics present, no requests and no limits -> two-tone value only (no bar)
/// - Metrics present + requests or limits -> two-tone value + progress bar + request tick +
///   hatched right 20% region when limit is unset.
fn render_workload_usage_cell(
    is_cpu: bool,
    usage: Option<f64>,
    requests: Option<f64>,
    limits: Option<f64>,
    theme: &ThemePalette,
) -> gpui::Div {
    let Some(u) = usage else {
        return div().text_color(theme.text_subtle).child("–");
    };
    let (num, unit) = if is_cpu {
        format_cpu_parts(u)
    } else {
        format_bytes_parts(u.max(0.0) as u64)
    };
    let val_el = render_unit_value(num, unit, theme);
    let has_req = requests.filter(|&r| r > 0.0).is_some();
    let has_lim = limits.filter(|&l| l > 0.0).is_some();
    if !has_req && !has_lim {
        return div().flex().items_center().child(val_el);
    }

    let req_v = requests.filter(|&r| r > 0.0);
    let lim_v = limits.filter(|&l| l > 0.0);
    let scale = lim_v.unwrap_or_else(|| (u.max(req_v.unwrap_or(0.0)) / 0.8).max(1.0));
    let used_ratio = ((u / scale) as f32).clamp(0.0, 1.0);
    let req_ratio = req_v.map(|r| ((r / scale) as f32).clamp(0.0, 1.0));

    let bar_color = if let Some(lim) = lim_v {
        let pct = u / lim;
        if pct > 0.95 {
            theme.danger_icon
        } else if pct > 0.90 {
            theme.warning_icon
        } else if is_cpu {
            theme.dataviz_cpu
        } else {
            theme.dataviz_memory
        }
    } else if is_cpu {
        theme.dataviz_cpu
    } else {
        theme.dataviz_memory
    };

    let mut track = div()
        .relative()
        .flex_1()
        .h(px(8.0))
        .rounded(px(2.0))
        .bg(theme.bg_muted)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .rounded_l(px(2.0))
                .when(used_ratio >= 0.99, |el| el.rounded(px(2.0)))
                .when(u > 0.0, |el| el.min_w(px(2.0)))
                .bg(bar_color)
                .w(gpui::relative(used_ratio)),
        );

    // Aptakube's right-20% hatched region when no limit is set (`!e.limit`)
    if lim_v.is_none() {
        let mut hatch = div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(gpui::relative(0.20))
            .flex()
            .items_stretch()
            .justify_between()
            .px(px(1.0));
        for _ in 0..4 {
            hatch = hatch.child(div().w(px(1.5)).h_full().bg(theme.bg_default));
        }
        track = track.child(hatch);
    }

    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .w_full()
        .child(div().min_w(px(46.0)).flex_shrink_0().child(val_el))
        .child(
            div()
                .relative()
                .flex_1()
                .h(px(8.0))
                .child(track)
                .when_some(req_ratio.filter(|&rr| rr > 0.0 && rr <= 1.0), |el, rr| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(-1.5))
                            .bottom(px(-1.5))
                            .left(gpui::relative(rr))
                            .w(px(1.5))
                            .bg(theme.icon_muted),
                    )
                }),
        )
}

fn render_unit_value(num: String, unit: &'static str, theme: &ThemePalette) -> gpui::Div {
    div()
        .flex()
        .items_baseline()
        .child(
            div()
                .text_size(px(13.5))
                .text_color(theme.text_default)
                .child(num),
        )
        .when(!unit.is_empty(), |el| {
            el.child(
                div()
                    .pl(px(1.5))
                    .text_size(px(11.0))
                    .text_color(theme.text_subtle)
                    .child(unit),
            )
        })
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
        "Age" | "Last Seen" => ib.created_at.cmp(&ia.created_at),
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
        "Ready" | "Containers" | "Completions" | "Succeeded" | "Failures" | "Healthy Pods" | "Min/Max Pods" => {
            let va = ia.columns.get(sort_col).map(|s| s.as_str()).unwrap_or("");
            let vb = ib.columns.get(sort_col).map(|s| s.as_str()).unwrap_or("");
            match (parse_ratio(va), parse_ratio(vb)) {
                (Some(ra), Some(rb)) => ra.cmp(&rb),
                _ => va.cmp(vb),
            }
        }
        "Keys" | "Rev" | "Revision" | "Desired" | "Current" | "Available" | "Updated" | "Up-to-date" | "Active" | "Active Jobs" | "Count" | "Replicas" | "Ingress Rules" | "Egress Rules" | "Allowed Disruptions" | "Value" => {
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
        assert_eq!(compare_resource_items(&p2, &p1, 6, "Restarts"), std::cmp::Ordering::Less);
        // Age: p2 is newer -> smaller Age than p1
        assert_eq!(compare_resource_items(&p2, &p1, 12, "Age"), std::cmp::Ordering::Less);
        // CPU Usage: 50m < 250m
        assert_eq!(compare_resource_items(&p2, &p1, 4, "CPU Usage"), std::cmp::Ordering::Less);
        // Memory Usage: 200Mi < 1Gi
        assert_eq!(compare_resource_items(&p1, &p2, 5, "Memory Usage"), std::cmp::Ordering::Less);
    }
}
