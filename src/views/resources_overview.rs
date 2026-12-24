use crate::k8s::cache::{WatchSubscription, wait_any_change};
use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{
    ResourceItem, find_spec_by_path, format_bytes, format_cpu, parse_cpu_millicores, parse_memory_bytes,
};
use crate::k8s::runtime;
use crate::k8s::watcher::{NodeMetric, PodMetric};
use crate::preferences::MetricsRefreshInterval;
use crate::theme::ThemePalette;
use crate::ui::components::{
    btn_copy_permalink, btn_refresh_metrics, card_container, context_pill, empty_state, icon_svg,
    progress_bar, window_header_bar,
};
use crate::ui::namespace_picker::{NamespacePicker, NamespacePickerEvent};
use gpui::{ClipboardItem, Context, Entity, Subscription, div, prelude::*, px};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;
use tokio::task::AbortHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkloadFilter {
    NearLimit,
    OverRequest,
    UnusedRequests,
}

impl WorkloadFilter {
    fn thresholds(self) -> &'static [u32] {
        match self {
            WorkloadFilter::NearLimit => &[70, 80, 90, 95],
            WorkloadFilter::OverRequest => &[100, 125, 150, 200],
            WorkloadFilter::UnusedRequests => &[50, 25, 10, 5],
        }
    }

    fn default_threshold(self) -> u32 {
        match self {
            WorkloadFilter::NearLimit => 80,
            WorkloadFilter::OverRequest => 100,
            WorkloadFilter::UnusedRequests => 25,
        }
    }

    fn description(self, threshold: u32) -> String {
        match self {
            WorkloadFilter::NearLimit => format!("Pods using at least {threshold}% of their CPU or memory limit"),
            WorkloadFilter::OverRequest => format!("Pods exceeding {threshold}% of their CPU or memory request"),
            WorkloadFilter::UnusedRequests => format!("Pods using at most {threshold}% of their CPU or memory request"),
        }
    }

    fn basis_label(self) -> &'static str {
        match self {
            WorkloadFilter::NearLimit => "% of limit",
            WorkloadFilter::OverRequest | WorkloadFilter::UnusedRequests => "% of request",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortMetric {
    Cpu,
    Memory,
}

#[derive(Clone, Default)]
struct NodeUsage {
    context: String,
    name: String,
    cpu_used_m: Option<f64>,
    cpu_cap_m: f64,
    mem_used_b: Option<u64>,
    mem_cap_b: u64,
    pods_count: usize,
    pods_alloc: usize,
}

#[derive(Clone)]
struct WorkloadRow {
    context: String,
    namespace: String,
    pod_name: String,
    oom_killed: bool,
    cpu_usage_m: Option<f64>,
    cpu_req_m: Option<f64>,
    cpu_lim_m: Option<f64>,
    mem_usage_b: Option<u64>,
    mem_req_b: Option<u64>,
    mem_lim_b: Option<u64>,
    cpu_pct: Option<f64>,
    mem_pct: Option<f64>,
}

pub enum ResourcesAction {
    NamespacesChanged(Vec<String>),
    OpenPod {
        context: String,
        namespace: Option<String>,
        name: String,
    },
    Toast {
        title: String,
        message: Option<String>,
        is_error: bool,
    },
}

pub struct ResourcesOverviewView {
    pool: ClusterPool,
    contexts: Vec<String>,
    namespaces: Vec<String>,
    ns_picker: Entity<NamespacePicker>,
    pending_ns_emit: Option<Vec<String>>,
    pending_toast_emit: Option<(String, Option<String>, bool)>,
    metrics_interval: MetricsRefreshInterval,
    loading: bool,
    filter: WorkloadFilter,
    threshold_pct: u32,
    sort_by: SortMetric,
    sort_desc: bool,
    collapsed_groups: HashSet<String>,
    nodes: Vec<NodeUsage>,
    pods: Vec<ResourceItem>,
    has_metrics: bool,
    watch_abort: Option<AbortHandle>,
    _sub: Subscription,
    _task: Option<gpui::Task<()>>,
    _manual_metrics_task: Option<gpui::Task<()>>,
}

impl Drop for ResourcesOverviewView {
    fn drop(&mut self) {
        if let Some(h) = self.watch_abort.take() {
            h.abort();
        }
    }
}

impl ResourcesOverviewView {
    pub fn new(
        pool: ClusterPool,
        contexts: Vec<String>,
        namespaces: Vec<String>,
        available_namespaces: Vec<String>,
        metrics_interval: MetricsRefreshInterval,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Self {
        let ns_picker = cx.new(|cx| NamespacePicker::new(available_namespaces, namespaces.clone(), theme, cx));
        let sub = cx.subscribe(&ns_picker, |this, _, ev: &NamespacePickerEvent, cx| {
            let NamespacePickerEvent::Changed(nss) = ev;
            this.namespaces = nss.clone();
            this.pending_ns_emit = Some(nss.clone());
            this.start_watch(false, cx);
        });
        let filter = WorkloadFilter::NearLimit;
        let mut view = Self {
            pool,
            contexts,
            namespaces,
            ns_picker,
            pending_ns_emit: None,
            pending_toast_emit: None,
            metrics_interval,
            loading: true,
            filter,
            threshold_pct: filter.default_threshold(),
            sort_by: SortMetric::Memory,
            sort_desc: true,
            collapsed_groups: HashSet::new(),
            nodes: Vec::new(),
            pods: Vec::new(),
            has_metrics: false,
            watch_abort: None,
            _sub: sub,
            _task: None,
            _manual_metrics_task: None,
        };
        view.start_watch(false, cx);
        view
    }

    pub fn sync_theme(&mut self, theme: ThemePalette, cx: &mut Context<Self>) {
        self.ns_picker.update(cx, |p, cx| p.sync_theme(theme, cx));
    }

    pub fn is_input_focused(&self, window: &gpui::Window, cx: &gpui::App) -> bool {
        self.ns_picker.read(cx).is_input_focused(window, cx)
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
            self.start_watch(false, cx);
        }
    }

    pub fn set_metrics_interval(&mut self, interval: MetricsRefreshInterval, cx: &mut Context<Self>) {
        if self.metrics_interval != interval {
            self.metrics_interval = interval;
            self.start_watch(false, cx);
        }
    }

    /// 1:1 Aptakube `b_` manual metrics refresh for Resources Overview.
    pub fn refresh_metrics_manual(&mut self, cx: &mut Context<Self>) {
        if self.contexts.is_empty() {
            return;
        }
        let pool = self.pool.clone();
        let contexts = self.contexts.clone();
        let namespaces = self.namespaces.clone();
        let (tx, rx) = async_channel::bounded(1);

        runtime::spawn(async move {
            let store = pool.store().clone();
            let node_spec = find_spec_by_path("v1/Node", &[]).unwrap();
            let pod_spec = find_spec_by_path("v1/Pod", &[]).unwrap();
            let mut raw_nodes = HashMap::new();
            let mut raw_pods = HashMap::new();
            let mut nm_map = HashMap::new();
            let mut pm_map = HashMap::new();
            let mut succeeded = Vec::new();
            let mut failed = Vec::new();
            for c in &contexts {
                if let Some(v) = store.query(c, &[], &node_spec) {
                    raw_nodes.insert(c.clone(), v);
                }
                if let Some(v) = store.query(c, &namespaces, &pod_spec) {
                    raw_pods.insert(c.clone(), v);
                }
                let (nm_res, pm_res) = tokio::join!(
                    store.fetch_node_metrics_cached_result(&pool, c, Duration::ZERO),
                    store.fetch_pod_metrics_cached_result(&pool, c, Duration::ZERO),
                );
                let mut ok_any = false;
                if let Ok(nm) = nm_res {
                    nm_map.insert(c.clone(), nm);
                    ok_any = true;
                }
                if let Ok(pm) = pm_res {
                    pm_map.insert(c.clone(), pm);
                    ok_any = true;
                }
                if ok_any {
                    succeeded.push(c.clone());
                } else {
                    failed.push(c.clone());
                }
            }
            let (nu, ap, hm) = Self::build_overview(&contexts, &raw_nodes, &raw_pods, &nm_map, &pm_map);
            let _ = tx.send((nu, ap, hm, succeeded, failed)).await;
        });

        self._manual_metrics_task = Some(cx.spawn(async move |this, cx| {
            if let Ok((nodes, pods, has_metrics, succeeded, failed)) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    if !succeeded.is_empty() {
                        this.nodes = nodes;
                        this.pods = pods;
                        this.has_metrics = has_metrics;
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

    fn build_overview(
        contexts: &[String],
        raw_nodes_by_ctx: &HashMap<String, Vec<ResourceItem>>,
        raw_pods_by_ctx: &HashMap<String, Vec<ResourceItem>>,
        n_metrics_by_ctx: &HashMap<String, HashMap<String, NodeMetric>>,
        p_metrics_by_ctx: &HashMap<String, HashMap<String, PodMetric>>,
    ) -> (Vec<NodeUsage>, Vec<ResourceItem>, bool) {
        let mut node_usages = Vec::new();
        let mut all_pods = Vec::new();
        let mut any_metrics = false;

        for ctx in contexts {
            let raw_nodes = raw_nodes_by_ctx.get(ctx).cloned().unwrap_or_default();
            let mut ctx_pods = raw_pods_by_ctx.get(ctx).cloned().unwrap_or_default();
            let n_metrics = n_metrics_by_ctx.get(ctx);
            let p_metrics = p_metrics_by_ctx.get(ctx);
            if n_metrics.map(|m| !m.is_empty()).unwrap_or(false)
                || p_metrics.map(|m| !m.is_empty()).unwrap_or(false)
            {
                any_metrics = true;
            }

            let mut pods_per_node: HashMap<String, usize> = HashMap::new();
            for pod in &mut ctx_pods {
                let phase = pod.raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("");
                if phase != "Failed" && phase != "Succeeded" {
                    if let Some(nn) = pod.raw.pointer("/spec/nodeName").and_then(|v| v.as_str()) {
                        *pods_per_node.entry(nn.to_string()).or_insert(0) += 1;
                    }
                }
                let key = format!("{}/{}", pod.namespace.as_deref().unwrap_or(""), pod.name);
                if let Some(pm) = p_metrics.and_then(|m| m.get(&key)) {
                    pod.apply_metrics(Some(pm.cpu_m), Some(pm.mem_bytes));
                }
            }

            for n in raw_nodes {
                let cpu_cap = n.raw.pointer("/status/allocatable/cpu").and_then(|v| v.as_str()).and_then(parse_cpu_millicores).unwrap_or(1000.0);
                let mem_cap = n.raw.pointer("/status/allocatable/memory").and_then(|v| v.as_str()).and_then(parse_memory_bytes).unwrap_or(1);
                let pods_alloc = n.raw.pointer("/status/allocatable/pods").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()).unwrap_or(110);
                let m = n_metrics.and_then(|mm| mm.get(&n.name));
                node_usages.push(NodeUsage {
                    context: ctx.clone(),
                    pods_count: pods_per_node.get(&n.name).copied().unwrap_or(0),
                    pods_alloc,
                    cpu_used_m: m.map(|x| x.cpu_m),
                    cpu_cap_m: cpu_cap,
                    mem_used_b: m.map(|x| x.mem_bytes),
                    mem_cap_b: mem_cap,
                    name: n.name,
                });
            }

            all_pods.extend(ctx_pods);
        }
        (node_usages, all_pods, any_metrics)
    }

    fn start_watch(&mut self, force_resync: bool, cx: &mut Context<Self>) {
        if let Some(h) = self.watch_abort.take() {
            h.abort();
        }
        self._task = None;

        let store = self.pool.store().clone();
        let node_spec = find_spec_by_path("v1/Node", &[]).unwrap();
        let pod_spec = find_spec_by_path("v1/Pod", &[]).unwrap();

        // 0ms Instant Hydration from shared ResourceStore + MetricsCache
        let mut init_nodes = HashMap::new();
        let mut init_pods = HashMap::new();
        let mut init_nm = HashMap::new();
        let mut init_pm = HashMap::new();
        let mut hydrated_any = false;
        for ctx in &self.contexts {
            if let Some(v) = store.query(ctx, &[], &node_spec) {
                hydrated_any = true;
                init_nodes.insert(ctx.clone(), v);
            }
            if let Some(v) = store.query(ctx, &self.namespaces, &pod_spec) {
                hydrated_any = true;
                init_pods.insert(ctx.clone(), v);
            }
            if let Some(m) = store.peek_node_metrics(ctx) {
                init_nm.insert(ctx.clone(), m);
            }
            if let Some(m) = store.peek_pod_metrics(ctx) {
                init_pm.insert(ctx.clone(), m);
            }
        }
        let (nu, ap, hm) = Self::build_overview(&self.contexts, &init_nodes, &init_pods, &init_nm, &init_pm);
        self.nodes = nu;
        self.pods = ap;
        self.has_metrics = hm;
        self.loading = !self.contexts.is_empty() && !hydrated_any;
        cx.notify();

        if self.contexts.is_empty() {
            return;
        }

        let pool = self.pool.clone();
        let contexts = self.contexts.clone();
        let namespaces = self.namespaces.clone();
        let poll_dur = self.metrics_interval.duration();
        let (tx, rx) = async_channel::bounded::<(Vec<NodeUsage>, Vec<ResourceItem>, bool, bool)>(4);

        let handle = runtime::spawn(async move {
            let store = pool.store().clone();
            let mut node_subs: Vec<WatchSubscription> = contexts
                .iter()
                .map(|c| {
                    if force_resync {
                        store.force_resync(&pool, c, &[], &node_spec)
                    } else {
                        store.subscribe(&pool, c, &[], &node_spec)
                    }
                })
                .collect();
            let mut pod_subs: Vec<WatchSubscription> = contexts
                .iter()
                .map(|c| {
                    if force_resync {
                        store.force_resync(&pool, c, &namespaces, &pod_spec)
                    } else {
                        store.subscribe(&pool, c, &namespaces, &pod_spec)
                    }
                })
                .collect();

            let mut nm_map = HashMap::new();
            let mut pm_map = HashMap::new();
            if poll_dur.is_some() || force_resync {
                let initial_age = if force_resync {
                    Duration::ZERO
                } else {
                    poll_dur.unwrap_or(Duration::from_secs(15)).min(Duration::from_secs(10))
                };
                for c in &contexts {
                    let (nm, pm) = tokio::join!(
                        store.fetch_node_metrics_cached(&pool, c, initial_age),
                        store.fetch_pod_metrics_cached(&pool, c, initial_age),
                    );
                    nm_map.insert(c.clone(), nm);
                    pm_map.insert(c.clone(), pm);
                }
            }

            let snapshot = |node_subs: &[WatchSubscription],
                            pod_subs: &[WatchSubscription],
                            nm_map: &HashMap<String, HashMap<String, NodeMetric>>,
                            pm_map: &HashMap<String, HashMap<String, PodMetric>>| {
                let mut raw_nodes = HashMap::new();
                let mut raw_pods = HashMap::new();
                let mut loading = false;
                for s in node_subs {
                    if s.status().loading {
                        loading = true;
                    }
                    raw_nodes.insert(s.context().to_string(), s.items(&[], false));
                }
                for s in pod_subs {
                    if s.status().loading {
                        loading = true;
                    }
                    raw_pods.insert(s.context().to_string(), s.items(&namespaces, true));
                }
                let (nu, ap, hm) = Self::build_overview(&contexts, &raw_nodes, &raw_pods, nm_map, pm_map);
                let is_loading = loading && nu.is_empty() && ap.is_empty();
                (nu, ap, hm, is_loading)
            };

            if tx.send(snapshot(&node_subs, &pod_subs, &nm_map, &pm_map)).await.is_err() {
                return;
            }

            let mut metrics_tick = tokio::time::interval(poll_dur.unwrap_or(Duration::from_secs(3600)));
            metrics_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            metrics_tick.tick().await; // consume immediate tick

            loop {
                tokio::select! {
                    ok = wait_any_change(&mut node_subs) => {
                        if !ok { break; }
                    }
                    ok = wait_any_change(&mut pod_subs) => {
                        if !ok { break; }
                    }
                    _ = metrics_tick.tick(), if poll_dur.is_some() => {
                        let poll_age = poll_dur
                            .unwrap_or(Duration::from_secs(15))
                            .min(Duration::from_secs(10));
                        for c in &contexts {
                            let (nm, pm) = tokio::join!(
                                store.fetch_node_metrics_cached(&pool, c, poll_age),
                                store.fetch_pod_metrics_cached(&pool, c, poll_age),
                            );
                            nm_map.insert(c.clone(), nm);
                            pm_map.insert(c.clone(), pm);
                        }
                    }
                }
                if tx.send(snapshot(&node_subs, &pod_subs, &nm_map, &pm_map)).await.is_err() {
                    break;
                }
            }
        });
        self.watch_abort = Some(handle.abort_handle());

        self._task = Some(cx.spawn(async move |this, cx| {
            while let Ok((nodes, pods, has_metrics, loading)) = rx.recv().await {
                let ok = this.update(cx, |this, cx| {
                    this.nodes = nodes;
                    this.pods = pods;
                    this.has_metrics = has_metrics;
                    this.loading = loading;
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        }));
    }

    fn compute_workload_rows(&self) -> Vec<WorkloadRow> {
        let thresh = self.threshold_pct as f64;
        let mut rows = Vec::new();
        for p in &self.pods {
            let phase = p.raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("");
            if phase == "Succeeded" || phase == "Failed" {
                continue;
            }
            let oom_killed = p
                .raw
                .pointer("/status/containerStatuses")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter().any(|c| {
                        c.pointer("/lastState/terminated/reason")
                            .and_then(|v| v.as_str())
                            == Some("OOMKilled")
                    })
                })
                .unwrap_or(false);

            let (cpu_pct, mem_pct) = match self.filter {
                WorkloadFilter::NearLimit => (
                    match (p.cpu_usage_m, p.cpu_lim_m) {
                        (Some(u), Some(l)) if l > 0.0 => Some((u / l) * 100.0),
                        _ => None,
                    },
                    match (p.mem_usage_bytes, p.mem_lim_bytes) {
                        (Some(u), Some(l)) if l > 0 => Some((u as f64 / l as f64) * 100.0),
                        _ => None,
                    },
                ),
                WorkloadFilter::OverRequest | WorkloadFilter::UnusedRequests => (
                    match (p.cpu_usage_m, p.cpu_req_m) {
                        (Some(u), Some(r)) if r > 0.0 => Some((u / r) * 100.0),
                        _ => None,
                    },
                    match (p.mem_usage_bytes, p.mem_req_bytes) {
                        (Some(u), Some(r)) if r > 0 => Some((u as f64 / r as f64) * 100.0),
                        _ => None,
                    },
                ),
            };

            let matches = match self.filter {
                WorkloadFilter::NearLimit => {
                    oom_killed
                        || cpu_pct.map(|v| v >= thresh).unwrap_or(false)
                        || mem_pct.map(|v| v >= thresh).unwrap_or(false)
                }
                WorkloadFilter::OverRequest => {
                    cpu_pct.map(|v| v >= thresh).unwrap_or(false)
                        || mem_pct.map(|v| v >= thresh).unwrap_or(false)
                }
                WorkloadFilter::UnusedRequests => {
                    cpu_pct.map(|v| v <= thresh).unwrap_or(false)
                        || mem_pct.map(|v| v <= thresh).unwrap_or(false)
                }
            };

            if matches {
                rows.push(WorkloadRow {
                    context: p.context.clone(),
                    namespace: p.namespace.clone().unwrap_or_else(|| "default".to_string()),
                    pod_name: p.name.clone(),
                    oom_killed,
                    cpu_usage_m: p.cpu_usage_m,
                    cpu_req_m: p.cpu_req_m,
                    cpu_lim_m: p.cpu_lim_m,
                    mem_usage_b: p.mem_usage_bytes,
                    mem_req_b: p.mem_req_bytes,
                    mem_lim_b: p.mem_lim_bytes,
                    cpu_pct,
                    mem_pct,
                });
            }
        }
        rows
    }

    pub fn render_view(
        &mut self,
        theme: &ThemePalette,
        window: &mut gpui::Window,
        on_action: impl Fn(ResourcesAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if let Some(nss) = self.pending_ns_emit.take() {
            let oa = on_action.clone();
            window.defer(cx, move |w, cx| {
                oa(ResourcesAction::NamespacesChanged(nss), w, cx);
            });
        }
        if let Some((title, message, is_error)) = self.pending_toast_emit.take() {
            let oa = on_action.clone();
            window.defer(cx, move |w, cx| {
                oa(ResourcesAction::Toast { title, message, is_error }, w, cx);
            });
        }

        let oa_perm = on_action.clone();
        let permalink = format!(
            "skiff://new_window/explore/{}/{}/resources",
            self.contexts.join(","),
            if self.namespaces.is_empty() {
                "_".to_string()
            } else {
                self.namespaces.join(",")
            },
        );

        let header = window_header_bar(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(48.0))
                .px(px(12.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_shrink_0(),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(self.ns_picker.clone())
                    .when(self.loading, |el| {
                        el.child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Refreshing…"))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        btn_refresh_metrics("res-refresh-metrics", theme).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.refresh_metrics_manual(cx);
                            },
                        )),
                    )
                    .child(
                        btn_copy_permalink("res-permalink", theme).on_click(cx.listener(
                            move |_, _, w, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(permalink.clone()));
                                oa_perm(
                                    ResourcesAction::Toast {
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

        let mut body = div()
            .w_full()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(18.0));

        if !self.has_metrics && !self.loading {
            body = body.child(
                div()
                    .p(px(10.0))
                    .rounded(px(7.0))
                    .bg(theme.bg_card)
                    .border_1()
                    .border_color(theme.border_default)
                    .text_size(px(12.0))
                    .text_color(theme.text_subtle)
                    .child("No live usage metrics available. Install metrics-server in the cluster to view CPU and memory utilization."),
            );
        }

        // Nodes grid
        let mut nodes_grid = div().flex().flex_wrap().gap(px(12.0));
        for n in &self.nodes {
            let cpu_ratio = n.cpu_used_m.map(|u| (u / n.cpu_cap_m.max(1.0)) as f32).unwrap_or(0.0);
            let mem_ratio = n.mem_used_b.map(|u| (u as f64 / n.mem_cap_b.max(1) as f64) as f32).unwrap_or(0.0);
            let pod_ratio = n.pods_count as f32 / n.pods_alloc.max(1) as f32;

            nodes_grid = nodes_grid.child(
                card_container(theme)
                    .w(px(320.0))
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(n.name.clone()))
                            .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child(n.context.clone())),
                    )
                    .child(usage_row(
                        "CPU",
                        n.cpu_used_m.map(format_cpu).unwrap_or_else(|| "–".into()),
                        format_cpu(n.cpu_cap_m),
                        cpu_ratio,
                        theme.dataviz_cpu,
                        theme,
                    ))
                    .child(usage_row(
                        "Memory",
                        n.mem_used_b.map(format_bytes).unwrap_or_else(|| "–".into()),
                        format_bytes(n.mem_cap_b),
                        mem_ratio,
                        theme.dataviz_memory,
                        theme,
                    ))
                    .child(usage_row(
                        "Pods",
                        n.pods_count.to_string(),
                        n.pods_alloc.to_string(),
                        pod_ratio,
                        theme.info_icon,
                        theme,
                    )),
            );
        }

        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_default).child(format!("Nodes ({})", self.nodes.len())))
                .child(if self.nodes.is_empty() {
                    empty_state("icons/server.svg", "No nodes found", "Check cluster connectivity", theme).into_any_element()
                } else {
                    nodes_grid.into_any_element()
                }),
        );

        // Workloads collapsible tree grouped by Context -> Namespace -> Pods (matching Aptakube)
        let mut wl_rows = self.compute_workload_rows();
        let sort_by = self.sort_by;
        let sort_desc = self.sort_desc;
        wl_rows.sort_by(|a, b| {
            let va = match sort_by {
                SortMetric::Cpu => a.cpu_pct.unwrap_or(-1.0),
                SortMetric::Memory => a.mem_pct.unwrap_or(-1.0),
            };
            let vb = match sort_by {
                SortMetric::Cpu => b.cpu_pct.unwrap_or(-1.0),
                SortMetric::Memory => b.mem_pct.unwrap_or(-1.0),
            };
            let ord = va.partial_cmp(&vb).unwrap_or(std::cmp::Ordering::Equal);
            if sort_desc { ord.reverse() } else { ord }
        });

        let show_ctx_group = self.contexts.len() > 1;
        let mut tree: BTreeMap<String, BTreeMap<String, Vec<WorkloadRow>>> = BTreeMap::new();
        for row in wl_rows {
            tree.entry(row.context.clone())
                .or_default()
                .entry(row.namespace.clone())
                .or_default()
                .push(row);
        }

        let basis_hint = self.filter.basis_label();
        let cpu_arrow = if self.sort_by == SortMetric::Cpu {
            if self.sort_desc { " ↓" } else { " ↑" }
        } else {
            ""
        };
        let mem_arrow = if self.sort_by == SortMetric::Memory {
            if self.sort_desc { " ↓" } else { " ↑" }
        } else {
            ""
        };

        let mut wl_card = card_container(theme).flex().flex_col().overflow_hidden();
        wl_card = wl_card.child(
            div()
                .flex()
                .items_center()
                .px(px(14.0))
                .py(px(8.0))
                .border_b_1()
                .border_color(theme.border_card)
                .text_size(px(11.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_subtle)
                .child(div().flex_1().child("Workload / Pod"))
                .child(
                    div()
                        .id("wl-sort-cpu")
                        .w(px(170.0))
                        .text_right()
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme.text_default))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.sort_by == SortMetric::Cpu {
                                this.sort_desc = !this.sort_desc;
                            } else {
                                this.sort_by = SortMetric::Cpu;
                                this.sort_desc = true;
                            }
                            cx.notify();
                        }))
                        .child(format!("CPU ({basis_hint}){cpu_arrow}")),
                )
                .child(
                    div()
                        .id("wl-sort-mem")
                        .w(px(180.0))
                        .text_right()
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme.text_default))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.sort_by == SortMetric::Memory {
                                this.sort_desc = !this.sort_desc;
                            } else {
                                this.sort_by = SortMetric::Memory;
                                this.sort_desc = true;
                            }
                            cx.notify();
                        }))
                        .child(format!("Memory ({basis_hint}){mem_arrow}")),
                ),
        );

        if tree.is_empty() {
            wl_card = wl_card.child(
                div()
                    .p(px(20.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_subtle)
                    .child(format!("No pods match: {}.", self.filter.description(self.threshold_pct))),
            );
        } else {
            let mut row_idx = 0usize;
            for (ctx_name, ns_map) in tree {
                let ctx_key = format!("ctx:{ctx_name}");
                let ctx_open = !self.collapsed_groups.contains(&ctx_key);
                if show_ctx_group {
                    let k_tog = ctx_key.clone();
                    let ns_cnt = ns_map.len();
                    wl_card = wl_card.child(
                        div()
                            .id(gpui::SharedString::from(format!("wl-ctx-{ctx_name}")))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(12.0))
                            .py(px(7.0))
                            .bg(theme.bg_subtle)
                            .border_b_1()
                            .border_color(theme.border_subtle)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.collapsed_groups.remove(&k_tog) {
                                    this.collapsed_groups.insert(k_tog.clone());
                                }
                                cx.notify();
                            }))
                            .child(icon_svg(
                                if ctx_open { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" },
                                12.0,
                                theme.icon_muted,
                            ))
                            .child(context_pill(&ctx_name, None, theme))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_subtle)
                                    .child(format!("{ns_cnt} {}", if ns_cnt == 1 { "namespace" } else { "namespaces" })),
                            ),
                    );
                }

                if !show_ctx_group || ctx_open {
                    for (ns_name, items) in ns_map {
                        let ns_key = format!("ns:{ctx_name}:{ns_name}");
                        let ns_open = !self.collapsed_groups.contains(&ns_key);
                        let ns_tog = ns_key.clone();
                        let pod_cnt = items.len();
                        let indent = if show_ctx_group { 24.0 } else { 12.0 };
                        wl_card = wl_card.child(
                            div()
                                .id(gpui::SharedString::from(format!("wl-ns-{ctx_name}-{ns_name}")))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .pl(px(indent))
                                .pr(px(12.0))
                                .py(px(6.0))
                                .bg(theme.bg_default)
                                .border_b_1()
                                .border_color(theme.border_subtle)
                                .hover(|s| s.bg(theme.bg_hover))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.collapsed_groups.remove(&ns_tog) {
                                        this.collapsed_groups.insert(ns_tog.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(icon_svg(
                                    if ns_open { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" },
                                    11.5,
                                    theme.icon_muted,
                                ))
                                .child(div().text_size(px(12.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(ns_name.clone()))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_subtle)
                                        .child(format!("{pod_cnt} {}", if pod_cnt == 1 { "pod" } else { "pods" })),
                                ),
                        );

                        if ns_open {
                            for p in items {
                                let i = row_idx;
                                row_idx += 1;
                                let cpu_denom = match self.filter {
                                    WorkloadFilter::NearLimit => p.cpu_lim_m,
                                    _ => p.cpu_req_m,
                                };
                                let mem_denom = match self.filter {
                                    WorkloadFilter::NearLimit => p.mem_lim_b,
                                    _ => p.mem_req_b,
                                };
                                let cpu_str = format!(
                                    "{} / {}{}",
                                    p.cpu_usage_m.map(format_cpu).unwrap_or_else(|| "–".into()),
                                    cpu_denom.map(format_cpu).unwrap_or_else(|| "–".into()),
                                    p.cpu_pct.map(|v| format!(" ({:.0}%)", v)).unwrap_or_default(),
                                );
                                let mem_str = format!(
                                    "{} / {}{}",
                                    p.mem_usage_b.map(format_bytes).unwrap_or_else(|| "–".into()),
                                    mem_denom.map(format_bytes).unwrap_or_else(|| "–".into()),
                                    p.mem_pct.map(|v| format!(" ({:.0}%)", v)).unwrap_or_default(),
                                );
                                let oa_pod = on_action.clone();
                                let c_open = p.context.clone();
                                let ns_open_val = Some(p.namespace.clone());
                                let nm_open = p.pod_name.clone();
                                let cpu_color = pct_color(p.cpu_pct, self.filter, theme);
                                let mem_color = pct_color(p.mem_pct, self.filter, theme);

                                wl_card = wl_card.child(
                                    div()
                                        .id(("res-pod", i))
                                        .flex()
                                        .items_center()
                                        .pl(px(indent + 18.0))
                                        .pr(px(14.0))
                                        .py(px(6.5))
                                        .border_b_1()
                                        .border_color(theme.border_subtle)
                                        .hover(|s| s.bg(theme.bg_hover))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_, _, w, cx| {
                                            oa_pod(
                                                ResourcesAction::OpenPod {
                                                    context: c_open.clone(),
                                                    namespace: ns_open_val.clone(),
                                                    name: nm_open.clone(),
                                                },
                                                w,
                                                cx,
                                            );
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .text_size(px(12.0))
                                                        .text_color(theme.text_default)
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .whitespace_nowrap()
                                                        .child(p.pod_name),
                                                )
                                                .when(p.oom_killed, |el| {
                                                    el.child(
                                                        div()
                                                            .px(px(5.0))
                                                            .py(px(0.5))
                                                            .rounded(px(4.0))
                                                            .bg(theme.danger_bg_subtle)
                                                            .border_1()
                                                            .border_color(theme.danger_border_subtle)
                                                            .text_size(px(10.0))
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(theme.danger_text)
                                                            .child("OOMKilled"),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .w(px(170.0))
                                                .text_right()
                                                .font_family(crate::theme::MONO_FONT)
                                                .text_size(px(11.0))
                                                .text_color(cpu_color)
                                                .child(cpu_str),
                                        )
                                        .child(
                                            div()
                                                .w(px(180.0))
                                                .text_right()
                                                .font_family(crate::theme::MONO_FONT)
                                                .text_size(px(11.0))
                                                .text_color(mem_color)
                                                .child(mem_str),
                                        ),
                                );
                            }
                        }
                    }
                }
            }
        }

        let wl_section = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_default).child("Workloads"))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child(self.filter.description(self.threshold_pct))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .p(px(2.0))
                                    .rounded(px(6.0))
                                    .bg(theme.bg_muted)
                                    .border_1()
                                    .border_color(theme.border_default)
                                    .children(self.filter.thresholds().iter().copied().map(|th| {
                                        let active = self.threshold_pct == th;
                                        div()
                                            .id(gpui::SharedString::from(format!("wl-th-{th}")))
                                            .px(px(7.0))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .bg(if active { theme.bg_card } else { theme.transparent() })
                                            .text_size(px(11.0))
                                            .font_family(crate::theme::MONO_FONT)
                                            .text_color(if active { theme.text_strong } else { theme.text_subtle })
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.threshold_pct = th;
                                                cx.notify();
                                            }))
                                            .child(format!("{th}%"))
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .p(px(2.0))
                                    .rounded(px(6.0))
                                    .bg(theme.bg_muted)
                                    .border_1()
                                    .border_color(theme.border_default)
                                    .children([
                                        (WorkloadFilter::NearLimit, "Near limit", "wl-f-lim"),
                                        (WorkloadFilter::OverRequest, "Over request", "wl-f-over"),
                                        (WorkloadFilter::UnusedRequests, "Unused requests", "wl-f-unused"),
                                    ].into_iter().map(|(f, label, id)| {
                                        let active = self.filter == f;
                                        div()
                                            .id(id)
                                            .px(px(8.0))
                                            .py(px(2.5))
                                            .rounded(px(4.0))
                                            .bg(if active { theme.bg_card } else { theme.transparent() })
                                            .text_size(px(11.0))
                                            .text_color(if active { theme.text_strong } else { theme.text_subtle })
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.filter = f;
                                                this.threshold_pct = f.default_threshold();
                                                cx.notify();
                                            }))
                                            .child(label)
                                    })),
                            ),
                    ),
            )
            .child(wl_card);

        body = body.child(wl_section);

        // Namespaces resource consumption summary table (matching Aptakube Resources Overview `Rb`)
        struct NsResAgg {
            pods: usize,
            cpu_used_m: f64,
            has_cpu_usage: bool,
            cpu_req_m: f64,
            cpu_lim_m: f64,
            mem_used_b: u64,
            has_mem_usage: bool,
            mem_req_b: u64,
            mem_lim_b: u64,
        }
        let mut ns_agg: BTreeMap<String, NsResAgg> = BTreeMap::new();
        for pod in &self.pods {
            let ns_key = pod.namespace.clone().unwrap_or_else(|| "default".to_string());
            let entry = ns_agg.entry(ns_key).or_insert(NsResAgg {
                pods: 0,
                cpu_used_m: 0.0,
                has_cpu_usage: false,
                cpu_req_m: 0.0,
                cpu_lim_m: 0.0,
                mem_used_b: 0,
                has_mem_usage: false,
                mem_req_b: 0,
                mem_lim_b: 0,
            });
            entry.pods += 1;
            if let Some(u) = pod.cpu_usage_m {
                entry.cpu_used_m += u;
                entry.has_cpu_usage = true;
            }
            if let Some(r) = pod.cpu_req_m {
                entry.cpu_req_m += r;
            }
            if let Some(l) = pod.cpu_lim_m {
                entry.cpu_lim_m += l;
            }
            if let Some(u) = pod.mem_usage_bytes {
                entry.mem_used_b = entry.mem_used_b.saturating_add(u);
                entry.has_mem_usage = true;
            }
            if let Some(r) = pod.mem_req_bytes {
                entry.mem_req_b = entry.mem_req_b.saturating_add(r);
            }
            if let Some(l) = pod.mem_lim_bytes {
                entry.mem_lim_b = entry.mem_lim_b.saturating_add(l);
            }
        }
        if !ns_agg.is_empty() {
            let mut ns_sorted: Vec<(String, NsResAgg)> = ns_agg.into_iter().collect();
            ns_sorted.sort_by(|a, b| {
                if self.sort_by == SortMetric::Cpu {
                    b.1.cpu_used_m
                        .partial_cmp(&a.1.cpu_used_m)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| b.1.cpu_req_m.partial_cmp(&a.1.cpu_req_m).unwrap_or(std::cmp::Ordering::Equal))
                } else {
                    b.1.mem_used_b
                        .cmp(&a.1.mem_used_b)
                        .then_with(|| b.1.mem_req_b.cmp(&a.1.mem_req_b))
                }
            });

            let mut ns_card = card_container(theme).flex().flex_col().overflow_hidden().child(
                div()
                    .flex()
                    .items_center()
                    .h(px(32.0))
                    .px(px(14.0))
                    .border_b_1()
                    .border_color(theme.border_card)
                    .text_size(px(11.5))
                    .text_color(theme.text_subtle)
                    .child(div().flex_1().min_w(px(150.0)).child("Namespace"))
                    .child(div().w(px(64.0)).flex_shrink_0().text_right().child("Pods"))
                    .child(div().w(px(108.0)).flex_shrink_0().text_right().child("CPU Usage"))
                    .child(div().w(px(150.0)).flex_shrink_0().text_right().child("CPU Req / Lim"))
                    .child(div().w(px(108.0)).flex_shrink_0().text_right().child("Mem Usage"))
                    .child(div().w(px(155.0)).flex_shrink_0().text_right().child("Mem Req / Lim")),
            );

            for (ni, (ns_name, agg)) in ns_sorted.into_iter().enumerate() {
                let cpu_u = if agg.has_cpu_usage { format_cpu(agg.cpu_used_m) } else { "–".into() };
                let cpu_rl = format!(
                    "{} / {}",
                    if agg.cpu_req_m > 0.0 { format_cpu(agg.cpu_req_m) } else { "–".into() },
                    if agg.cpu_lim_m > 0.0 { format_cpu(agg.cpu_lim_m) } else { "–".into() },
                );
                let mem_u = if agg.has_mem_usage { format_bytes(agg.mem_used_b) } else { "–".into() };
                let mem_rl = format!(
                    "{} / {}",
                    if agg.mem_req_b > 0 { format_bytes(agg.mem_req_b) } else { "–".into() },
                    if agg.mem_lim_b > 0 { format_bytes(agg.mem_lim_b) } else { "–".into() },
                );
                ns_card = ns_card.child(
                    div()
                        .id(("res-ns-row", ni))
                        .flex()
                        .items_center()
                        .h(px(34.0))
                        .px(px(14.0))
                        .border_b_1()
                        .border_color(theme.border_subtle)
                        .hover(|s| s.bg(theme.bg_hover))
                        .text_size(px(12.5))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(150.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text_default)
                                .child(ns_name),
                        )
                        .child(div().w(px(64.0)).flex_shrink_0().text_right().font_family(crate::theme::MONO_FONT).text_size(px(12.0)).text_color(theme.text_subtle).child(agg.pods.to_string()))
                        .child(div().w(px(108.0)).flex_shrink_0().text_right().font_family(crate::theme::MONO_FONT).text_size(px(12.0)).text_color(theme.dataviz_cpu).child(cpu_u))
                        .child(div().w(px(150.0)).flex_shrink_0().text_right().font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_muted).child(cpu_rl))
                        .child(div().w(px(108.0)).flex_shrink_0().text_right().font_family(crate::theme::MONO_FONT).text_size(px(12.0)).text_color(theme.dataviz_memory).child(mem_u))
                        .child(div().w(px(155.0)).flex_shrink_0().text_right().font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_muted).child(mem_rl)),
                );
            }

            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_default).child("Namespaces"))
                    .child(ns_card),
            );
        }

        div()
            .id("res-view-root")
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.bg_default)
            .on_click(cx.listener(|this, _, _, cx| {
                this.ns_picker.update(cx, |p, cx| {
                    if p.open {
                        p.open = false;
                        cx.notify();
                    }
                });
            }))
            .child(header)
            .child(
                div()
                    .id("res-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

fn pct_color(pct: Option<f64>, filter: WorkloadFilter, theme: &ThemePalette) -> gpui::Hsla {
    let Some(v) = pct else {
        return theme.text_subtle;
    };
    match filter {
        WorkloadFilter::NearLimit => {
            if v >= 90.0 {
                theme.danger_text
            } else if v >= 75.0 {
                theme.warning_text
            } else {
                theme.text_muted
            }
        }
        WorkloadFilter::OverRequest => {
            if v >= 150.0 {
                theme.danger_text
            } else if v >= 100.0 {
                theme.warning_text
            } else {
                theme.text_muted
            }
        }
        WorkloadFilter::UnusedRequests => {
            if v <= 15.0 {
                theme.info_text
            } else {
                theme.text_muted
            }
        }
    }
}

fn usage_row(
    label: &str,
    used: String,
    cap: String,
    ratio: f32,
    color: gpui::Hsla,
    theme: &ThemePalette,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(11.5))
                .child(div().text_color(theme.text_muted).child(label.to_string()))
                .child(
                    div()
                        .font_family(crate::theme::MONO_FONT)
                        .text_color(theme.text_default)
                        .child(format!("{used} / {cap}")),
                ),
        )
        .child(progress_bar(ratio, color, theme))
}
