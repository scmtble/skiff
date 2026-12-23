use crate::k8s::actions::{
    LogEvent, PodFileEntry, apply_yaml, fetch_single_resource, list_pod_files, read_pod_file,
    stream_pod_logs, to_clean_yaml,
};
use crate::k8s::cache::{WatchSubscription, wait_any_change};
use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{
    ResourceItem, ResourceSpec, StatusSeverity, decode_helm_release_secret, find_spec_by_kind,
    find_spec_by_path, format_age, format_bytes, format_bytes_parts, format_cpu, format_cpu_parts,
    parse_cpu_millicores, parse_memory_bytes,
};
use crate::k8s::runtime;
use crate::k8s::watcher::{PodMetric, fetch_pod_container_metrics};
use crate::theme::ThemePalette;
use crate::ui::ansi::parse_ansi_line;
use crate::ui::code_editor::CodeEditor;
use crate::ui::components::{
    btn_ghost, btn_outline, btn_primary, card_container, chip,
    empty_state, icon_svg, no_window_drag, status_dot, window_header_bar,
};
use crate::ui::log_viewer::{
    CompiledSearch, LogEntry, LogFormat, LogLevel, LogSearchMode, LogTimeRange, LogTimestampMode,
    build_histogram, common_pod_prefix, entry_passes_filter, format_log_timestamp,
    parse_log_entry, stream_color,
};
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::views::types::DetailSubTab;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use gpui::{ClipboardItem, Context, Entity, Focusable, MouseButton, ScrollHandle, Subscription, UniformListScrollHandle, div, point, prelude::*, px, uniform_list};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use tokio::task::AbortHandle;

pub enum DetailAction {
    OpenList(String),
    OpenRelated {
        context: String,
        namespace: Option<String>,
        name: String,
        spec: ResourceSpec,
    },
    OpenShell {
        context: String,
        namespace: String,
        pod: String,
        container: Option<String>,
    },
    OpenNodeShell {
        context: String,
        node: String,
    },
    OpenPortForward {
        context: String,
        namespace: String,
        kind: String,
        name: String,
        port: u16,
    },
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
    ToggleCordon {
        context: String,
        name: String,
        unschedulable: bool,
    },
    TriggerCronJob {
        context: String,
        namespace: String,
        name: String,
    },
    Reconcile {
        context: String,
        namespace: Option<String>,
        spec: ResourceSpec,
        name: String,
    },
    Delete {
        context: String,
        namespace: Option<String>,
        spec: ResourceSpec,
        name: String,
    },
    Toast {
        title: String,
        message: Option<String>,
        is_error: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogMenu {
    Levels,
    Streams,
    Since,
    Display,
}

#[derive(Clone, Copy)]
struct HScrollDrag {
    start_x: f32,
    start_scroll_x: f32,
    max_x: f32,
    track_w: f32,
    is_revisions: bool,
}

pub struct ResourceDetailView {
    pub context: String,
    pub namespace: Option<String>,
    pub name: String,
    pub spec: ResourceSpec,
    pool: ClusterPool,
    subtab: DetailSubTab,
    loading: bool,
    error: Option<String>,
    item: Option<ResourceItem>,
    raw: Option<Value>,
    related_pods: Vec<ResourceItem>,
    revisions: Vec<ResourceItem>,
    events: Vec<ResourceItem>,
    node_cpu_usage_m: Option<f64>,
    node_mem_usage_bytes: Option<u64>,
    container_metrics: HashMap<String, (f64, u64)>,
    active_container_tab: Option<String>,
    show_revisions_tab: bool,
    labels_collapsed: bool,
    show_all_labels: bool,
    show_all_annotations: bool,
    revealed_secrets: HashSet<String>,

    // YAML tab state
    yaml_editor: Entity<CodeEditor>,
    yaml_editing: bool,
    yaml_error: Option<String>,
    show_managed_fields: bool,

    // Logs tab state (1:1 Aptakube LogViewer)
    log_entries: Vec<LogEntry>,
    log_paused: bool,
    log_format: LogFormat,
    log_timestamp_mode: LogTimestampMode,
    log_line_wrap: bool,
    log_show_histogram: bool,
    log_search_mode: LogSearchMode,
    log_regex: bool,
    log_case_sensitive: bool,
    log_find_idx: usize,
    log_enabled_levels: HashSet<LogLevel>,
    log_time_range: LogTimeRange,
    log_selected_pods: HashSet<String>,
    log_selected_containers: HashSet<String>,
    log_open_menu: Option<LogMenu>,
    log_filter_input: Entity<TextInput>,
    log_filter: String,
    log_selected_pod: Option<String>,
    log_selected_container: Option<String>,
    log_aborts: Vec<AbortHandle>,
    log_scroll: UniformListScrollHandle,
    log_hscroll: ScrollHandle,
    log_hscroll_drag: Option<(f32, f32, f32, f32)>,
    log_wrap_scroll: ScrollHandle,
    _log_task: Option<gpui::Task<()>>,

    // Files tab state
    files_path: String,
    files_entries: Vec<PodFileEntry>,
    files_preview_name: Option<String>,
    files_preview_content: Option<String>,
    files_error: Option<String>,

    // Whole-page 2D scroll handles & horizontal scrollbar drag state (matching Aptakube's overflow-auto page)
    overview_scroll: ScrollHandle,
    revisions_scroll: ScrollHandle,
    hscroll_drag: Option<HScrollDrag>,

    watch_abort: Option<AbortHandle>,
    _watch_task: Option<gpui::Task<()>>,
    subtab_initialized: bool,

    focus_handle: gpui::FocusHandle,
    _sub: Subscription,
    pub theme: ThemePalette,
}

impl Drop for ResourceDetailView {
    fn drop(&mut self) {
        for h in self.log_aborts.drain(..) {
            h.abort();
        }
        if let Some(h) = self.watch_abort.take() {
            h.abort();
        }
    }
}

impl ResourceDetailView {
    pub fn new(
        pool: ClusterPool,
        context: String,
        namespace: Option<String>,
        name: String,
        spec: ResourceSpec,
        initial_subtab: DetailSubTab,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Self {
        let yaml_editor = cx.new(|cx| {
            let mut ed = CodeEditor::new("", theme, cx);
            ed.read_only = true;
            ed
        });
        let log_filter_input = cx.new(|cx| TextInput::new("Find logs…", theme, cx));
        let sub = cx.subscribe(&log_filter_input, |this, _, ev: &TextInputEvent, cx| {
            match ev {
                TextInputEvent::Changed(v) => {
                    this.log_filter = v.clone();
                    this.log_find_idx = 0;
                    cx.notify();
                }
                TextInputEvent::Escaped => {
                    this.log_filter_input.update(cx, |i, cx| i.clear(cx));
                    this.log_filter.clear();
                    this.log_find_idx = 0;
                    cx.notify();
                }
                TextInputEvent::Submitted(_) => {
                    this.log_find_idx = this.log_find_idx.saturating_add(1);
                    cx.notify();
                }
            }
        });

        let mut view = Self {
            context,
            namespace,
            name,
            spec,
            pool,
            subtab: initial_subtab,
            loading: true,
            error: None,
            item: None,
            raw: None,
            related_pods: Vec::new(),
            revisions: Vec::new(),
            events: Vec::new(),
            node_cpu_usage_m: None,
            node_mem_usage_bytes: None,
            container_metrics: HashMap::new(),
            active_container_tab: None,
            show_revisions_tab: false,
            labels_collapsed: false,
            show_all_labels: false,
            show_all_annotations: false,
            revealed_secrets: HashSet::new(),
            yaml_editor,
            yaml_editing: false,
            yaml_error: None,
            show_managed_fields: false,
            log_entries: Vec::new(),
            log_paused: false,
            log_format: LogFormat::Structured,
            log_timestamp_mode: LogTimestampMode::Utc,
            log_line_wrap: false,
            log_show_histogram: true,
            log_search_mode: LogSearchMode::Find,
            log_regex: false,
            log_case_sensitive: false,
            log_find_idx: 0,
            log_enabled_levels: LogLevel::ALL.iter().copied().collect(),
            log_time_range: LogTimeRange::Tail,
            log_selected_pods: HashSet::new(),
            log_selected_containers: HashSet::new(),
            log_open_menu: None,
            log_filter_input,
            log_filter: String::new(),
            log_selected_pod: None,
            log_selected_container: None,
            log_aborts: Vec::new(),
            log_scroll: UniformListScrollHandle::new(),
            log_hscroll: ScrollHandle::new(),
            log_hscroll_drag: None,
            log_wrap_scroll: ScrollHandle::new(),
            _log_task: None,
            files_path: "/".to_string(),
            files_entries: Vec::new(),
            files_preview_name: None,
            files_preview_content: None,
            files_error: None,
            overview_scroll: ScrollHandle::new(),
            revisions_scroll: ScrollHandle::new(),
            hscroll_drag: None,
            watch_abort: None,
            _watch_task: None,
            subtab_initialized: false,
            focus_handle: cx.focus_handle(),
            _sub: sub,
            theme,
        };
        view.start_watch(false, cx);
        view
    }

    pub fn sync_theme(&mut self, theme: ThemePalette, cx: &mut Context<Self>) {
        self.theme = theme;
        self.yaml_editor.update(cx, |e, cx| {
            e.theme = theme;
            cx.notify();
        });
        self.log_filter_input.update(cx, |i, cx| {
            i.theme = theme;
            cx.notify();
        });
    }

    pub fn is_input_focused(&self, window: &gpui::Window, cx: &gpui::App) -> bool {
        self.yaml_editing
            || self.yaml_editor.read(cx).focus_handle(cx).is_focused(window)
            || self.log_filter_input.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.start_watch(true, cx);
    }

    fn needs_related_pods(kind: &str) -> bool {
        matches!(
            kind,
            "Node"
                | "Deployment"
                | "StatefulSet"
                | "DaemonSet"
                | "ReplicaSet"
                | "Job"
                | "PodDisruptionBudget"
                | "Service"
        )
    }

    fn revision_spec_for(kind: &str) -> Option<ResourceSpec> {
        match kind {
            "Deployment" => find_spec_by_path("apps/v1/ReplicaSet", &[]),
            "StatefulSet" | "DaemonSet" => Some(ResourceSpec {
                path: "apps/v1/ControllerRevision".to_string(),
                group: "apps".to_string(),
                version: "v1".to_string(),
                kind: "ControllerRevision".to_string(),
                plural: "controllerrevisions".to_string(),
                title: "ControllerRevisions".to_string(),
                namespaced: true,
                shortcut: None,
                is_helm_virtual: false,
            }),
            "CronJob" => find_spec_by_path("batch/v1/Job", &[]),
            _ => None,
        }
    }

    fn filter_related_pods(
        spec: &ResourceSpec,
        name: &str,
        ns: Option<&str>,
        raw: &Value,
        all_pods: Vec<ResourceItem>,
        p_metrics: Option<&HashMap<String, PodMetric>>,
    ) -> Vec<ResourceItem> {
        let mut out = Vec::new();
        if spec.kind == "Node" {
            for mut p in all_pods {
                let phase = p.raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("");
                if phase == "Failed" || phase == "Succeeded" {
                    continue;
                }
                if p.raw.pointer("/spec/nodeName").and_then(|v| v.as_str()) == Some(name) {
                    let key = format!("{}/{}", p.namespace.as_deref().unwrap_or(""), p.name);
                    if let Some(pm) = p_metrics.and_then(|m| m.get(&key)) {
                        p.apply_metrics(Some(pm.cpu_m), Some(pm.mem_bytes));
                    }
                    out.push(p);
                }
            }
        } else if let Some(ns_str) = ns {
            let sel_ptr = if spec.kind == "Service" {
                "/spec/selector"
            } else {
                "/spec/selector/matchLabels"
            };
            if let Some(sel) = raw.pointer(sel_ptr).and_then(|v| v.as_object()) {
                if !sel.is_empty() {
                    for mut p in all_pods {
                        if p.namespace.as_deref() != Some(ns_str) {
                            continue;
                        }
                        let matched = sel.iter().all(|(k, v)| {
                            v.as_str()
                                .map(|sv| p.labels.get(k).map(|pv| pv == sv).unwrap_or(false))
                                .unwrap_or(false)
                        });
                        if matched {
                            let key = format!("{}/{}", p.namespace.as_deref().unwrap_or(""), p.name);
                            if let Some(pm) = p_metrics.and_then(|m| m.get(&key)) {
                                p.apply_metrics(Some(pm.cpu_m), Some(pm.mem_bytes));
                            }
                            out.push(p);
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    fn filter_revisions(kind: &str, owner_uid: &str, all_revs: Vec<ResourceItem>) -> Vec<ResourceItem> {
        let mut owned: Vec<ResourceItem> = all_revs
            .into_iter()
            .filter(|r| r.owner_refs.iter().any(|o| o.uid == owner_uid))
            .collect();
        match kind {
            "Deployment" => {
                owned.sort_by(|a, b| {
                    let ra = a
                        .annotations
                        .get("deployment.kubernetes.io/revision")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    let rb = b
                        .annotations
                        .get("deployment.kubernetes.io/revision")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    rb.cmp(&ra).then_with(|| b.created_at.cmp(&a.created_at))
                });
            }
            "StatefulSet" | "DaemonSet" => {
                owned.sort_by(|a, b| {
                    let ra = a.raw.get("revision").and_then(|v| v.as_i64()).unwrap_or(0);
                    let rb = b.raw.get("revision").and_then(|v| v.as_i64()).unwrap_or(0);
                    rb.cmp(&ra).then_with(|| b.created_at.cmp(&a.created_at))
                });
            }
            "CronJob" => {
                owned.sort_by(|a, b| b.created_at.cmp(&a.created_at));
            }
            _ => {}
        }
        owned
    }

    fn filter_events(name: &str, ns: Option<&str>, all_events: Vec<ResourceItem>) -> Vec<ResourceItem> {
        let mut out: Vec<ResourceItem> = all_events
            .into_iter()
            .filter(|ev| {
                let obj_name = ev
                    .raw
                    .pointer("/regarding/name")
                    .or_else(|| ev.raw.pointer("/involvedObject/name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if obj_name != name {
                    return false;
                }
                if let Some(ns_str) = ns {
                    let obj_ns = ev
                        .raw
                        .pointer("/regarding/namespace")
                        .or_else(|| ev.raw.pointer("/involvedObject/namespace"))
                        .and_then(|v| v.as_str())
                        .or(ev.namespace.as_deref());
                    if let Some(ons) = obj_ns {
                        if ons != ns_str {
                            return false;
                        }
                    }
                }
                true
            })
            .collect();
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        out
    }

    fn start_watch(&mut self, force_resync: bool, cx: &mut Context<Self>) {
        if let Some(h) = self.watch_abort.take() {
            h.abort();
        }
        self._watch_task = None;
        self.error = None;

        let store = self.pool.store().clone();
        let pod_spec = find_spec_by_path("v1/Pod", &[]);
        let ev_spec = find_spec_by_path("events.k8s.io/v1/Event", &[]);
        let rev_spec = Self::revision_spec_for(&self.spec.kind);
        let ns_vec: Vec<String> = self.namespace.clone().into_iter().collect();
        let pod_ns_vec: Vec<String> = if self.spec.kind == "Node" {
            Vec::new()
        } else {
            ns_vec.clone()
        };

        // 0ms Instant Hydration from shared ResourceStore + MetricsCache
        if let Some(cached_item) = store.get(&self.context, &self.spec, self.namespace.as_deref(), &self.name) {
            let raw = cached_item.raw.clone();
            let pm_peek = store.peek_pod_metrics(&self.context);
            if self.spec.kind == "Node" {
                if let Some(nm) = store.peek_node_metrics(&self.context).and_then(|m| m.get(&self.name).cloned()) {
                    self.node_cpu_usage_m = Some(nm.cpu_m);
                    self.node_mem_usage_bytes = Some(nm.mem_bytes);
                }
            }
            if Self::needs_related_pods(&self.spec.kind) {
                if let Some(ref ps) = pod_spec {
                    if let Some(pods) = store.query(&self.context, &pod_ns_vec, ps) {
                        self.related_pods = Self::filter_related_pods(
                            &self.spec,
                            &self.name,
                            self.namespace.as_deref(),
                            &raw,
                            pods,
                            pm_peek.as_ref(),
                        );
                    }
                }
            }
            if let Some(ref rs) = rev_spec {
                if let Some(revs) = store.query(&self.context, &ns_vec, rs) {
                    self.revisions = Self::filter_revisions(&self.spec.kind, &cached_item.uid, revs);
                }
            }
            if let Some(ref es) = ev_spec {
                if let Some(evs) = store.query(&self.context, &ns_vec, es) {
                    self.events = Self::filter_events(&self.name, self.namespace.as_deref(), evs);
                }
            }
            self.raw = Some(raw);
            self.item = Some(cached_item);
            self.loading = false;
            if !self.yaml_editing {
                self.sync_yaml_editor(cx);
            }
            if !self.subtab_initialized {
                self.subtab_initialized = true;
                if self.subtab == DetailSubTab::Logs {
                    self.start_logs(cx);
                } else if self.subtab == DetailSubTab::Files {
                    self.load_files(self.files_path.clone(), cx);
                }
            }
        } else {
            self.loading = true;
        }
        cx.notify();

        let pool = self.pool.clone();
        let ctx = self.context.clone();
        let ns = self.namespace.clone();
        let name = self.name.clone();
        let spec = self.spec.clone();

        type DetailPayload = Result<
            (
                Value,
                ResourceItem,
                Vec<ResourceItem>,
                Vec<ResourceItem>,
                Vec<ResourceItem>,
                Option<f64>,
                Option<u64>,
                HashMap<String, (f64, u64)>,
            ),
            String,
        >;
        let (tx, rx) = async_channel::bounded::<DetailPayload>(4);

        let handle = runtime::spawn(async move {
            let store = pool.store().clone();
            let mut subs: Vec<WatchSubscription> = Vec::new();
            let main_idx = 0usize;
            subs.push(if force_resync {
                store.force_resync(&pool, &ctx, &ns_vec, &spec)
            } else {
                store.subscribe(&pool, &ctx, &ns_vec, &spec)
            });

            let pod_idx = if Self::needs_related_pods(&spec.kind) {
                pod_spec.as_ref().map(|ps| {
                    let idx = subs.len();
                    subs.push(store.subscribe(&pool, &ctx, &pod_ns_vec, ps));
                    idx
                })
            } else {
                None
            };

            let rev_idx = rev_spec.as_ref().map(|rs| {
                let idx = subs.len();
                subs.push(store.subscribe(&pool, &ctx, &ns_vec, rs));
                idx
            });

            let ev_idx = ev_spec.as_ref().map(|es| {
                let idx = subs.len();
                subs.push(store.subscribe(&pool, &ctx, &ns_vec, es));
                idx
            });

            let mut fallback_item: Option<ResourceItem> = None;
            let mut node_cpu_m: Option<f64> = None;
            let mut node_mem_b: Option<u64> = None;
            let mut pod_metrics_map: HashMap<String, PodMetric> = HashMap::new();
            let mut container_metrics: HashMap<String, (f64, u64)> = HashMap::new();

            // Fetch initial metrics (shared TTL cache) + fallback single GET if watch hasn't hydrated yet
            let metric_age = if force_resync {
                std::time::Duration::from_secs(0)
            } else {
                std::time::Duration::from_secs(10)
            };

            if subs[main_idx].get_by_name(ns.as_deref(), &name).is_none() {
                if let Ok(raw) = fetch_single_resource(&pool, &ctx, &spec, ns.as_deref(), &name).await {
                    fallback_item = Some(ResourceItem::from_json(&ctx, &spec, raw));
                }
            }

            let refresh_metrics = |pool: &ClusterPool,
                                   store: &std::sync::Arc<crate::k8s::cache::ResourceStore>,
                                   spec: &ResourceSpec,
                                   ctx: &str,
                                   ns: Option<&str>,
                                   name: &str,
                                   related_pods: &[ResourceItem],
                                   max_age: std::time::Duration| {
                let pool = pool.clone();
                let store = store.clone();
                let kind = spec.kind.clone();
                let ctx = ctx.to_string();
                let ns = ns.map(String::from);
                let name = name.to_string();
                let running_names: Vec<String> = if matches!(kind.as_str(), "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job") {
                    related_pods
                        .iter()
                        .filter(|p| p.raw.pointer("/status/phase").and_then(|v| v.as_str()) == Some("Running"))
                        .take(6)
                        .map(|p| p.name.clone())
                        .collect()
                } else {
                    Vec::new()
                };
                async move {
                    let mut n_cpu = None;
                    let mut n_mem = None;
                    let mut p_map = HashMap::new();
                    let mut c_map: HashMap<String, (f64, u64)> = HashMap::new();
                    if kind == "Node" {
                        let (nm, pm) = tokio::join!(
                            store.fetch_node_metrics_cached(&pool, &ctx, max_age),
                            store.fetch_pod_metrics_cached(&pool, &ctx, max_age),
                        );
                        if let Some(m) = nm.get(&name) {
                            n_cpu = Some(m.cpu_m);
                            n_mem = Some(m.mem_bytes);
                        }
                        p_map = pm;
                    } else if kind == "Pod" {
                        if let Some(ns_str) = ns.as_deref() {
                            c_map = fetch_pod_container_metrics(&pool, &ctx, ns_str, &name).await;
                        }
                    } else if Self::needs_related_pods(&kind) {
                        p_map = store.fetch_pod_metrics_cached(&pool, &ctx, max_age).await;
                        if let Some(ns_str) = ns.as_deref() {
                            for pname in running_names {
                                let cm = fetch_pod_container_metrics(&pool, &ctx, ns_str, &pname).await;
                                for (cname, (cpu, mem)) in cm {
                                    let e = c_map.entry(cname).or_insert((0.0, 0));
                                    e.0 += cpu;
                                    e.1 = e.1.saturating_add(mem);
                                }
                            }
                        }
                    }
                    (n_cpu, n_mem, p_map, c_map)
                }
            };

            let build_and_send = |subs: &[WatchSubscription],
                                  fallback: &Option<ResourceItem>,
                                  n_cpu: Option<f64>,
                                  n_mem: Option<u64>,
                                  p_map: &HashMap<String, PodMetric>,
                                  c_map: &HashMap<String, (f64, u64)>|
             -> Option<(DetailPayload, Vec<ResourceItem>)> {
                let item = subs[main_idx]
                    .get_by_name(ns.as_deref(), &name)
                    .or_else(|| fallback.clone());
                let Some(item) = item else {
                    let st = subs[main_idx].status();
                    if let Some(err) = st.error {
                        return Some((Err(err), Vec::new()));
                    }
                    return None;
                };
                let raw = item.raw.clone();
                let related = pod_idx
                    .map(|idx| {
                        let all_pods = subs[idx].items(&pod_ns_vec, true);
                        Self::filter_related_pods(&spec, &name, ns.as_deref(), &raw, all_pods, Some(p_map))
                    })
                    .unwrap_or_default();
                let revisions = rev_idx
                    .map(|idx| {
                        let all_revs = subs[idx].items(&ns_vec, true);
                        Self::filter_revisions(&spec.kind, &item.uid, all_revs)
                    })
                    .unwrap_or_default();
                let events = ev_idx
                    .map(|idx| {
                        let all_evs = subs[idx].items(&ns_vec, true);
                        Self::filter_events(&name, ns.as_deref(), all_evs)
                    })
                    .unwrap_or_default();
                let rel_clone = related.clone();
                Some((
                    Ok((raw, item, events, related, revisions, n_cpu, n_mem, c_map.clone())),
                    rel_clone,
                ))
            };

            // Initial emit + immediate metrics fetch
            let mut latest_related = Vec::new();
            if let Some((payload, rel)) =
                build_and_send(&subs, &fallback_item, node_cpu_m, node_mem_b, &pod_metrics_map, &container_metrics)
            {
                latest_related = rel;
                if tx.send(payload).await.is_err() {
                    return;
                }
            }
            let (nc, nm, pm, cm) =
                refresh_metrics(&pool, &store, &spec, &ctx, ns.as_deref(), &name, &latest_related, metric_age).await;
            node_cpu_m = nc;
            node_mem_b = nm;
            pod_metrics_map = pm;
            container_metrics = cm;
            if let Some((payload, rel)) =
                build_and_send(&subs, &fallback_item, node_cpu_m, node_mem_b, &pod_metrics_map, &container_metrics)
            {
                latest_related = rel;
                if tx.send(payload).await.is_err() {
                    return;
                }
            }

            let mut metrics_tick = tokio::time::interval(std::time::Duration::from_secs(15));
            metrics_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            metrics_tick.tick().await;

            loop {
                tokio::select! {
                    ok = wait_any_change(&mut subs) => {
                        if !ok { break; }
                        if subs[main_idx].get_by_name(ns.as_deref(), &name).is_some() {
                            fallback_item = None;
                        }
                    }
                    _ = metrics_tick.tick() => {
                        let (nc, nm, pm, cm) = refresh_metrics(
                            &pool,
                            &store,
                            &spec,
                            &ctx,
                            ns.as_deref(),
                            &name,
                            &latest_related,
                            std::time::Duration::from_secs(10),
                        )
                        .await;
                        node_cpu_m = nc;
                        node_mem_b = nm;
                        pod_metrics_map = pm;
                        container_metrics = cm;
                    }
                }
                if let Some((payload, rel)) =
                    build_and_send(&subs, &fallback_item, node_cpu_m, node_mem_b, &pod_metrics_map, &container_metrics)
                {
                    let newly_found_pods = latest_related.is_empty() && !rel.is_empty();
                    latest_related = rel;
                    if tx.send(payload).await.is_err() {
                        break;
                    }
                    if newly_found_pods && container_metrics.is_empty() {
                        let (nc, nm, pm, cm) = refresh_metrics(
                            &pool,
                            &store,
                            &spec,
                            &ctx,
                            ns.as_deref(),
                            &name,
                            &latest_related,
                            std::time::Duration::from_secs(10),
                        )
                        .await;
                        node_cpu_m = nc;
                        node_mem_b = nm;
                        pod_metrics_map = pm;
                        container_metrics = cm;
                        if let Some((payload2, _)) =
                            build_and_send(&subs, &fallback_item, node_cpu_m, node_mem_b, &pod_metrics_map, &container_metrics)
                        {
                            if tx.send(payload2).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            }
        });
        self.watch_abort = Some(handle.abort_handle());

        self._watch_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(res) = rx.recv().await {
                let ok = this.update(cx, |this, cx| {
                    this.loading = false;
                    match res {
                        Ok((raw, item, events, related, revisions, node_cpu_m, node_mem_b, container_metrics)) => {
                            this.error = None;
                            this.raw = Some(raw);
                            this.item = Some(item);
                            this.events = events;
                            this.related_pods = related;
                            this.revisions = revisions;
                            if node_cpu_m.is_some() || node_mem_b.is_some() {
                                this.node_cpu_usage_m = node_cpu_m;
                                this.node_mem_usage_bytes = node_mem_b;
                            }
                            if !container_metrics.is_empty() {
                                this.container_metrics = container_metrics;
                            }
                            if !this.yaml_editing {
                                this.sync_yaml_editor(cx);
                            }

                            if !this.subtab_initialized {
                                this.subtab_initialized = true;
                                if this.subtab == DetailSubTab::Logs {
                                    this.start_logs(cx);
                                } else if this.subtab == DetailSubTab::Files {
                                    this.load_files(this.files_path.clone(), cx);
                                }
                            }
                        }
                        Err(e) => {
                            if this.item.is_none() {
                                this.error = Some(e);
                            }
                        }
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        }));
    }

    fn sync_yaml_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(ref raw) = self.raw {
            if let Ok(text) = to_clean_yaml(raw, self.show_managed_fields) {
                self.yaml_editor.update(cx, |ed, cx| {
                    ed.set_value(text, cx);
                });
            }
        }
    }

    fn active_pod_and_containers(&self) -> (Option<String>, Vec<String>) {
        if self.spec.kind == "Pod" {
            let ctrs = self
                .raw
                .as_ref()
                .and_then(|r| r.pointer("/spec/containers"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|c| c.get("name").and_then(|v| v.as_str()).map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            return (Some(self.name.clone()), ctrs);
        }
        let pod_name = self
            .log_selected_pod
            .clone()
            .or_else(|| self.related_pods.first().map(|p| p.name.clone()));
        let ctrs = if let Some(ref pn) = pod_name {
            self.related_pods
                .iter()
                .find(|p| &p.name == pn)
                .map(|p| p.containers.iter().map(|c| c.name.clone()).collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        (pod_name, ctrs)
    }

    /// Return all available `(pod_name, Vec<(container_name, is_init)>)` targets for log streaming.
    fn available_log_targets(&self) -> Vec<(String, Vec<(String, bool)>)> {
        let extract_ctrs = |raw: &Value| -> Vec<(String, bool)> {
            let mut out = Vec::new();
            if let Some(arr) = raw.pointer("/spec/initContainers").and_then(|v| v.as_array()) {
                for c in arr {
                    if let Some(n) = c.get("name").and_then(|v| v.as_str()) {
                        out.push((n.to_string(), true));
                    }
                }
            }
            if let Some(arr) = raw.pointer("/spec/containers").and_then(|v| v.as_array()) {
                for c in arr {
                    if let Some(n) = c.get("name").and_then(|v| v.as_str()) {
                        out.push((n.to_string(), false));
                    }
                }
            }
            out
        };

        if self.spec.kind == "Pod" {
            let ctrs = self.raw.as_ref().map(extract_ctrs).unwrap_or_default();
            return vec![(self.name.clone(), ctrs)];
        }
        self.related_pods
            .iter()
            .map(|p| (p.name.clone(), extract_ctrs(&p.raw)))
            .collect()
    }

    fn start_logs(&mut self, cx: &mut Context<Self>) {
        for h in self.log_aborts.drain(..) {
            h.abort();
        }
        self._log_task = None;
        self.log_entries.clear();
        self.log_paused = false;

        let targets = self.available_log_targets();
        if targets.is_empty() {
            self.log_entries.push(LogEntry::Notice {
                timestamp: Utc::now(),
                timestamp_ms: Utc::now().timestamp_millis(),
                message: "No pods found to stream logs from.".to_string(),
            });
            cx.notify();
            return;
        }
        let Some(ns) = self.namespace.clone() else {
            return;
        };

        // Keep Files tab pod/container defaults synced
        if let Some((first_pod, first_ctrs)) = targets.first() {
            self.log_selected_pod = Some(first_pod.clone());
            self.log_selected_container = first_ctrs
                .iter()
                .find(|(_, is_init)| !is_init)
                .or_else(|| first_ctrs.first())
                .map(|(n, _)| n.clone());
        }

        // Build stream list: if user selected specific pods/containers, filter to those;
        // otherwise stream ALL pods and ALL regular (non-init) containers concurrently!
        let mut streams: Vec<(String, String)> = Vec::new();
        for (pod_name, ctrs) in &targets {
            if !self.log_selected_pods.is_empty() && !self.log_selected_pods.contains(pod_name) {
                continue;
            }
            for (cname, is_init) in ctrs {
                let include = if self.log_selected_containers.is_empty() {
                    !*is_init
                } else {
                    self.log_selected_containers.contains(cname)
                };
                if include {
                    streams.push((pod_name.clone(), cname.clone()));
                }
            }
        }
        streams.truncate(16);

        if streams.is_empty() {
            cx.notify();
            return;
        }

        let (tail_lines, since_seconds, previous) = self.log_time_range.to_log_params();
        let (tx, rx) = async_channel::unbounded();
        for (pod_name, cname) in streams {
            let h = stream_pod_logs(
                self.pool.clone(),
                self.context.clone(),
                ns.clone(),
                pod_name,
                Some(cname),
                tail_lines,
                since_seconds,
                previous,
                true,
                tx.clone(),
            );
            self.log_aborts.push(h);
        }

        self._log_task = Some(cx.spawn(async move |this, cx| {
            let mut batch: Vec<LogEvent> = Vec::new();
            while let Ok(ev) = rx.recv().await {
                batch.push(ev);
                while batch.len() < 128 {
                    match rx.try_recv() {
                        Ok(next) => batch.push(next),
                        Err(_) => break,
                    }
                }
                let drained = std::mem::take(&mut batch);
                let res = this.update(cx, |this, cx| {
                    if this.log_paused {
                        return;
                    }
                    let multi_stream = this.log_aborts.len() > 1;
                    for item in drained {
                        match item {
                            LogEvent::Line { pod, container, line } => {
                                if this.log_entries.len() >= 15000 {
                                    this.log_entries.drain(0..3000);
                                }
                                let entry = parse_log_entry(pod, container, &line);
                                if multi_stream {
                                    let ts = entry.timestamp_ms();
                                    let pos = this.log_entries.partition_point(|e| e.timestamp_ms() <= ts);
                                    this.log_entries.insert(pos, entry);
                                } else {
                                    this.log_entries.push(entry);
                                }
                            }
                            LogEvent::Error { pod, container, message } => {
                                this.log_entries.push(LogEntry::Notice {
                                    timestamp: Utc::now(),
                                    timestamp_ms: Utc::now().timestamp_millis(),
                                    message: format!("{pod}/{container}: {message}"),
                                });
                            }
                            LogEvent::Ended => {}
                        }
                    }
                    if !this.log_entries.is_empty() && !this.log_line_wrap {
                        this.log_scroll
                            .scroll_to_item(this.log_entries.len() - 1, gpui::ScrollStrategy::Bottom);
                    }
                    cx.notify();
                });
                if res.is_err() {
                    break;
                }
            }
        }));
    }

    fn load_files(&mut self, path: String, cx: &mut Context<Self>) {
        if !matches!(
            self.spec.kind.as_str(),
            "Pod" | "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job"
        ) {
            return;
        }
        let Some(ns) = self.namespace.clone() else {
            return;
        };
        let (pod_opt, ctrs) = self.active_pod_and_containers();
        let Some(pod) = pod_opt else {
            self.files_entries.clear();
            self.files_error = Some("No running pod found to browse files.".to_string());
            cx.notify();
            return;
        };
        let ctr = self.log_selected_container.clone().or_else(|| ctrs.first().cloned());
        self.files_path = path.clone();
        self.files_error = None;
        self.files_preview_name = None;
        self.files_preview_content = None;
        let ctx = self.context.clone();
        let (tx, rx) = async_channel::bounded(1);
        runtime::spawn(async move {
            let res = list_pod_files(&ctx, &ns, &pod, ctr.as_deref(), &path).await;
            let _ = tx.send(res).await;
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(list) => this.files_entries = list,
                        Err(e) => this.files_error = Some(e.to_string()),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn preview_file(&mut self, full_path: String, file_name: String, cx: &mut Context<Self>) {
        let Some(ns) = self.namespace.clone() else {
            return;
        };
        let (pod_opt, ctrs) = self.active_pod_and_containers();
        let Some(pod) = pod_opt else {
            return;
        };
        let ctr = self.log_selected_container.clone().or_else(|| ctrs.first().cloned());
        let ctx = self.context.clone();
        let (tx, rx) = async_channel::bounded(1);
        runtime::spawn(async move {
            let res = read_pod_file(&ctx, &ns, &pod, ctr.as_deref(), &full_path).await;
            let _ = tx.send(res).await;
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(content) => {
                            this.files_preview_name = Some(file_name);
                            this.files_preview_content = Some(content);
                        }
                        Err(e) => this.files_error = Some(e.to_string()),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn render_view(
        &mut self,
        log_prefs: &crate::preferences::LogViewerPrefs,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let severity = self.item.as_ref().map(|i| i.severity).unwrap_or(StatusSeverity::Neutral);
        let age_str = self
            .item
            .as_ref()
            .and_then(|i| i.created_at)
            .map(format_age)
            .unwrap_or_default();

        // Action buttons (rendered on the right side of the sub-tab strip, matching Aptakube)
        let mut actions = div().flex().items_center().gap(px(4.0)).flex_shrink_0();
        if matches!(
            self.spec.kind.as_str(),
            "Pod" | "Service" | "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet"
        ) {
            if let Some(ns) = self.namespace.clone() {
                let port_ptr = if self.spec.kind == "Pod" {
                    "/spec/containers/0/ports/0/containerPort"
                } else if self.spec.kind == "Service" {
                    "/spec/ports/0/port"
                } else {
                    "/spec/template/spec/containers/0/ports/0/containerPort"
                };
                let first_port = self
                    .raw
                    .as_ref()
                    .and_then(|r| r.pointer(port_ptr))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(80) as u16;
                let (pf_kind, pf_name) = if self.spec.kind == "DaemonSet" {
                    if let Some(first_pod) = self.related_pods.first() {
                        ("Pod".to_string(), first_pod.name.clone())
                    } else {
                        (self.spec.kind.clone(), self.name.clone())
                    }
                } else {
                    (self.spec.kind.clone(), self.name.clone())
                };
                let oa_pf = on_action.clone();
                let c = self.context.clone();
                actions = actions.child(
                    btn_ghost("det-pf-btn", theme)
                        .size(px(28.0))
                        .p_0()
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa_pf(
                                DetailAction::OpenPortForward {
                                    context: c.clone(),
                                    namespace: ns.clone(),
                                    kind: pf_kind.clone(),
                                    name: pf_name.clone(),
                                    port: first_port,
                                },
                                window,
                                cx,
                            );
                        }))
                        .child(icon_svg("icons/plug.svg", 15.0, theme.icon_default)),
                );
            }
        }
        if self.spec.kind == "Node" {
            let unsched = self.raw.as_ref().and_then(|r| r.pointer("/spec/unschedulable")).and_then(|v| v.as_bool()).unwrap_or(false);
            let oa_ns = on_action.clone();
            let (c2, n2) = (self.context.clone(), self.name.clone());
            actions = actions.child(
                btn_ghost("det-node-shell", theme)
                    .size(px(28.0))
                    .p_0()
                    .on_click(cx.listener(move |_, _, window, cx| {
                        oa_ns(DetailAction::OpenNodeShell { context: c2.clone(), node: n2.clone() }, window, cx);
                    }))
                    .child(icon_svg("icons/terminal.svg", 15.0, theme.icon_default)),
            );
            let oa_cd = on_action.clone();
            let (c, n) = (self.context.clone(), self.name.clone());
            actions = actions.child(
                btn_ghost("det-cordon", theme)
                    .size(px(28.0))
                    .p_0()
                    .on_click(cx.listener(move |_, _, window, cx| {
                        oa_cd(DetailAction::ToggleCordon { context: c.clone(), name: n.clone(), unschedulable: !unsched }, window, cx);
                    }))
                    .child(icon_svg(
                        if unsched { "icons/unlock.svg" } else { "icons/lock.svg" },
                        15.0,
                        if unsched { theme.warning_icon } else { theme.icon_default },
                    )),
            );
        }
        if self.spec.supports_scale() {
            if let Some(ns) = self.namespace.clone() {
                let reps = self.raw.as_ref().and_then(|r| r.pointer("/spec/replicas")).and_then(|v| v.as_i64()).unwrap_or(1) as i32;
                let oa_sc = on_action.clone();
                let (c, nm, sp) = (self.context.clone(), self.name.clone(), self.spec.clone());
                actions = actions.child(
                    btn_ghost("det-scale", theme)
                        .size(px(28.0))
                        .p_0()
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa_sc(DetailAction::Scale { context: c.clone(), namespace: ns.clone(), spec: sp.clone(), name: nm.clone(), replicas: reps }, window, cx);
                        }))
                        .child(icon_svg("icons/sliders.svg", 15.0, theme.icon_default)),
                );
            }
        }
        if self.spec.supports_restart() {
            if let Some(ns) = self.namespace.clone() {
                let oa_rs = on_action.clone();
                let (c, nm, sp) = (self.context.clone(), self.name.clone(), self.spec.clone());
                actions = actions.child(
                    btn_ghost("det-restart", theme)
                        .size(px(28.0))
                        .p_0()
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa_rs(DetailAction::Restart { context: c.clone(), namespace: ns.clone(), spec: sp.clone(), name: nm.clone() }, window, cx);
                        }))
                        .child(icon_svg("icons/refresh.svg", 15.0, theme.icon_default)),
                );
            }
        }
        if self.spec.kind == "CronJob" {
            if let Some(ns) = self.namespace.clone() {
                let oa_tr = on_action.clone();
                let (c, nm) = (self.context.clone(), self.name.clone());
                actions = actions.child(
                    btn_ghost("det-trigger", theme)
                        .size(px(28.0))
                        .p_0()
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa_tr(DetailAction::TriggerCronJob { context: c.clone(), namespace: ns.clone(), name: nm.clone() }, window, cx);
                        }))
                        .child(icon_svg("icons/play.svg", 15.0, theme.icon_default)),
                );
            }
        }
        if let Some(reconcile_label) = self.spec.supports_reconcile() {
            let oa_rec = on_action.clone();
            let (c, ns, nm, sp) = (self.context.clone(), self.namespace.clone(), self.name.clone(), self.spec.clone());
            actions = actions.child(
                btn_outline("det-reconcile", reconcile_label, theme)
                    .h(px(26.0))
                    .px(px(8.0))
                    .text_size(px(12.0))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        oa_rec(
                            DetailAction::Reconcile {
                                context: c.clone(),
                                namespace: ns.clone(),
                                spec: sp.clone(),
                                name: nm.clone(),
                            },
                            window,
                            cx,
                        );
                    })),
            );
        }
        if !self.spec.supports_restart() {
            actions = actions.child(
                btn_ghost("det-refresh", theme)
                    .size(px(28.0))
                    .p_0()
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                    .child(icon_svg("icons/refresh.svg", 14.0, theme.icon_muted)),
            );
        }
        if !self.spec.is_helm_virtual {
            let oa_del = on_action.clone();
            let (c, ns, nm, sp) = (self.context.clone(), self.namespace.clone(), self.name.clone(), self.spec.clone());
            actions = actions.child(
                no_window_drag(
                    div()
                        .id("det-delete")
                        .size(px(28.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.danger_bg_subtle))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa_del(DetailAction::Delete { context: c.clone(), namespace: ns.clone(), spec: sp.clone(), name: nm.clone() }, window, cx);
                        }))
                        .child(icon_svg("icons/trash.svg", 15.0, theme.danger_icon)),
                ),
            );
        }

        // Aptakube-style Header: breadcrumb (`context · Kind`) + large (`namespace / name` or `name`) + copy + status dot + age
        let oa_list = on_action.clone();
        let oa_copy_name = on_action.clone();
        let list_path = self.spec.path.clone();
        let name_copy = self.name.clone();
        let ns_prefix = self.namespace.clone().filter(|ns| !ns.is_empty());
        let header = window_header_bar(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .px(px(14.0))
                .pt(px(8.0))
                .pb(px(4.0))
                .flex_shrink_0(),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .child(div().text_color(theme.text_subtle).child(self.context.clone()))
                    .child(div().text_color(theme.text_placeholder).child("·"))
                    .child(
                        no_window_drag(
                            div()
                                .id("det-kind-link")
                                .text_color(theme.brand_400)
                                .hover(|s| s.underline())
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, w, cx| {
                                    oa_list(DetailAction::OpenList(list_path.clone()), w, cx);
                                }))
                                .child(self.spec.kind.clone()),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(5.0))
                            .min_w_0()
                            .text_size(px(20.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .when_some(ns_prefix, |el, ns| {
                                el.child(div().text_color(theme.text_muted).child(ns))
                                    .child(div().text_color(theme.text_subtle).child("/"))
                            })
                            .child(
                                div()
                                    .text_color(theme.text_default)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(self.name.clone()),
                            ),
                    )
                    .child(
                        btn_ghost("det-copy-name", theme)
                            .size(px(24.0))
                            .p_0()
                            .on_click(cx.listener(move |_, _, w, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(name_copy.clone()));
                                oa_copy_name(
                                    DetailAction::Toast {
                                        title: "Copied name".into(),
                                        message: None,
                                        is_error: false,
                                    },
                                    w,
                                    cx,
                                );
                            }))
                            .child(icon_svg("icons/copy.svg", 15.0, theme.icon_muted)),
                    )
                    .child(status_dot(severity, 8.0, theme))
                    .when(!age_str.is_empty(), |el| {
                        el.child(div().text_size(px(12.0)).text_color(theme.text_subtle).child(age_str))
                    }),
            );

        // Sub-tab strip (tabs left, action toolbar right — matching Aptakube, with per-container tabs for Pod and Revisions for Deployment!)
        let mut tabs = vec![(DetailSubTab::Overview, "Overview")];
        if self.spec.supports_logs() {
            tabs.push((DetailSubTab::Logs, "Logs"));
        }
        if matches!(
            self.spec.kind.as_str(),
            "Pod" | "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job"
        ) {
            tabs.push((DetailSubTab::Files, "Files"));
        }
        tabs.push((DetailSubTab::Yaml, "YAML"));
        tabs.push((DetailSubTab::Events, "Events"));

        let pod_container_names: Vec<String> = if self.spec.kind == "Pod" {
            let mut names = Vec::new();
            if let Some(ref raw) = self.raw {
                for ptr in ["/spec/initContainers", "/spec/containers"] {
                    if let Some(arr) = raw.pointer(ptr).and_then(|v| v.as_array()) {
                        for c in arr {
                            if let Some(cn) = c.get("name").and_then(|v| v.as_str()) {
                                names.push(cn.to_string());
                            }
                        }
                    }
                }
            }
            names
        } else {
            Vec::new()
        };

        let mut tab_items = div().flex().items_center().gap(px(8.0)).h_full();
        for &(st, label) in &tabs {
            let active = !self.show_revisions_tab && self.active_container_tab.is_none() && self.subtab == st;
            tab_items = tab_items.child(
                div()
                    .id(gpui::SharedString::from(format!("det-tab-{label}")))
                    .h_full()
                    .flex()
                    .items_center()
                    .px(px(6.0))
                    .border_b_2()
                    .border_color(if active { theme.bg_inverse } else { theme.transparent() })
                    .text_size(px(14.0))
                    .font_weight(if active { gpui::FontWeight::MEDIUM } else { gpui::FontWeight::NORMAL })
                    .text_color(if active { theme.text_default } else { theme.text_subtle })
                    .hover(|s| s.text_color(theme.text_default))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_revisions_tab = false;
                        this.active_container_tab = None;
                        this.subtab = st;
                        if st == DetailSubTab::Logs {
                            this.start_logs(cx);
                        } else if st == DetailSubTab::Files {
                            this.load_files(this.files_path.clone(), cx);
                        }
                        cx.notify();
                    }))
                    .child(label),
            );
            // Insert Revisions tab right after Overview for Deployment, StatefulSet, and DaemonSet (matching Aptakube!)
            if st == DetailSubTab::Overview && matches!(self.spec.kind.as_str(), "Deployment" | "StatefulSet" | "DaemonSet") {
                let is_rev_active = self.show_revisions_tab;
                tab_items = tab_items.child(
                    div()
                        .id("det-tab-revisions")
                        .h_full()
                        .flex()
                        .items_center()
                        .px(px(6.0))
                        .border_b_2()
                        .border_color(if is_rev_active { theme.bg_inverse } else { theme.transparent() })
                        .text_size(px(14.0))
                        .font_weight(if is_rev_active { gpui::FontWeight::MEDIUM } else { gpui::FontWeight::NORMAL })
                        .text_color(if is_rev_active { theme.text_default } else { theme.text_subtle })
                        .hover(|s| s.text_color(theme.text_default))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_container_tab = None;
                            this.show_revisions_tab = true;
                            cx.notify();
                        }))
                        .child("Revisions"),
                );
            }
            // Insert per-container tabs right after Overview for Pod (matching Aptakube!)
            if st == DetailSubTab::Overview && !pod_container_names.is_empty() {
                for (ci, cname) in pod_container_names.iter().enumerate() {
                    let is_c_active = self.active_container_tab.as_deref() == Some(cname.as_str());
                    let cn_click = cname.clone();
                    tab_items = tab_items.child(
                        div()
                            .id(("det-ctr-tab", ci))
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .px(px(6.0))
                            .border_b_2()
                            .border_color(if is_c_active { theme.bg_inverse } else { theme.transparent() })
                            .text_size(px(14.0))
                            .font_weight(if is_c_active { gpui::FontWeight::MEDIUM } else { gpui::FontWeight::NORMAL })
                            .text_color(if is_c_active { theme.text_default } else { theme.text_subtle })
                            .hover(|s| s.text_color(theme.text_default))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.show_revisions_tab = false;
                                this.active_container_tab = Some(cn_click.clone());
                                cx.notify();
                            }))
                            .child(icon_svg("icons/layers.svg", 13.5, if is_c_active { theme.text_default } else { theme.icon_muted }))
                            .child(cname.clone()),
                    );
                }
            }
        }

        let tab_strip = window_header_bar(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(10.0))
                .h(px(34.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_shrink_0(),
        )
        .child(no_window_drag(tab_items))
        .child(actions);

        let content = if let Some(ref err) = self.error {
            empty_state("icons/kubernetes.svg", "Failed to load resource", err.clone(), theme).into_any_element()
        } else if self.loading && self.raw.is_none() {
            div().p(px(24.0)).text_size(px(12.5)).text_color(theme.text_subtle).child("Loading resource…").into_any_element()
        } else if self.show_revisions_tab {
            self.render_revisions(theme, on_action, cx).into_any_element()
        } else if let Some(ctr_name) = self.active_container_tab.clone() {
            self.render_container_detail(&ctr_name, theme, on_action, cx).into_any_element()
        } else {
            match self.subtab {
                DetailSubTab::Overview => self.render_overview(theme, on_action, cx).into_any_element(),
                DetailSubTab::Logs => self.render_logs(log_prefs, theme, on_action.clone(), cx).into_any_element(),
                DetailSubTab::Files => self.render_files(theme, cx).into_any_element(),
                DetailSubTab::Yaml => self.render_yaml(theme, on_action, cx).into_any_element(),
                DetailSubTab::Events => self.render_events(theme).into_any_element(),
            }
        };

        let tab_order: Vec<DetailSubTab> = tabs.iter().map(|(st, _)| *st).collect();
        let tab_order_k = tab_order.clone();
        let fh_click = self.focus_handle.clone();

        div()
            .id("det-view-root")
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(theme.bg_default)
            .track_focus(&self.focus_handle)
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                w.focus(&fh_click, cx);
            })
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if let Some(drag) = this.hscroll_drag {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.hscroll_drag = None;
                        cx.notify();
                        return;
                    }
                    let dx = f32::from(ev.position.x) - drag.start_x;
                    let total_w = drag.track_w + drag.max_x;
                    let new_x = (drag.start_scroll_x + dx * (total_w / drag.track_w.max(1.0)))
                        .clamp(0.0, drag.max_x);
                    let handle = if drag.is_revisions {
                        &this.revisions_scroll
                    } else {
                        &this.overview_scroll
                    };
                    let cur_y = handle.offset().y;
                    handle.set_offset(point(px(-new_x), cur_y));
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
            // Detail keyboard shortcuts: e=YAML, l=Logs, Left/Right cycles sub-tabs
            .on_key_down(cx.listener(move |this, ev: &gpui::KeyDownEvent, w, cx| {
                if this.yaml_editing || this.log_filter_input.read(cx).focus_handle(cx).is_focused(w) {
                    return;
                }
                if ev.keystroke.modifiers.platform || ev.keystroke.modifiers.control {
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "e" => {
                        this.show_revisions_tab = false;
                        this.active_container_tab = None;
                        this.subtab = DetailSubTab::Yaml;
                        cx.notify();
                    }
                    "l" if this.spec.supports_logs() => {
                        this.show_revisions_tab = false;
                        this.active_container_tab = None;
                        this.subtab = DetailSubTab::Logs;
                        this.start_logs(cx);
                        cx.notify();
                    }
                    "left" => {
                        if let Some(pos) = tab_order_k.iter().position(|t| *t == this.subtab) {
                            this.show_revisions_tab = false;
                            this.active_container_tab = None;
                            let prev = (pos + tab_order_k.len() - 1) % tab_order_k.len();
                            this.subtab = tab_order_k[prev];
                            if this.subtab == DetailSubTab::Logs {
                                this.start_logs(cx);
                            } else if this.subtab == DetailSubTab::Files {
                                this.load_files(this.files_path.clone(), cx);
                            }
                            cx.notify();
                        }
                    }
                    "right" => {
                        if let Some(pos) = tab_order_k.iter().position(|t| *t == this.subtab) {
                            this.show_revisions_tab = false;
                            this.active_container_tab = None;
                            let next = (pos + 1) % tab_order_k.len();
                            this.subtab = tab_order_k[next];
                            if this.subtab == DetailSubTab::Logs {
                                this.start_logs(cx);
                            } else if this.subtab == DetailSubTab::Files {
                                this.load_files(this.files_path.clone(), cx);
                            }
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            }))
            .child(header)
            .child(tab_strip)
            .child(div().flex_1().min_h_0().w_full().min_w_0().overflow_hidden().child(content))
    }

    fn render_overview(
        &mut self,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut scroll = div()
            .id("det-overview-scroll")
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(22.0));

        let Some(raw) = self.raw.clone() else {
            return scroll.size_full().into_any_element();
        };
        let Some(item) = self.item.clone() else {
            return scroll.size_full().into_any_element();
        };

        // Dedicated Aptakube-exact Node, Pod & Multi-Pod Workload Overview layouts
        if self.spec.kind == "Node" {
            return self.render_node_overview(&item, &raw, theme, on_action, cx).into_any_element();
        }
        if self.spec.kind == "Pod" {
            return self.render_pod_overview(&item, &raw, theme, on_action, cx).into_any_element();
        }
        if matches!(
            self.spec.kind.as_str(),
            "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job" | "CronJob"
        ) {
            return self.render_workload_overview(&item, &raw, theme, on_action, cx).into_any_element();
        }

        // 1. Universal Aptakube Collapsible Owner | Labels | Annotations Box (matching Aptakube `un` component)
        let labels_vec: Vec<(String, String)> = item.labels.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let annos_vec: Vec<(String, String)> = item.annotations.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let l_limit = if self.show_all_labels { labels_vec.len() } else { 3.min(labels_vec.len()) };
        let a_limit = if self.show_all_annotations { annos_vec.len() } else { 3.min(annos_vec.len()) };
        let l_extra = labels_vec.len().saturating_sub(l_limit);
        let a_extra = annos_vec.len().saturating_sub(a_limit);
        let has_owners = !item.owner_refs.is_empty();

        let top_meta_box = div()
            .w_full()
            .flex_shrink_0()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border_default)
            .bg(theme.bg_default)
            .p(px(10.0))
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(
                div()
                    .id("gen-meta-collapse")
                    .size(px(20.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(theme.bg_hover))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .flex_shrink_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.labels_collapsed = !this.labels_collapsed;
                        cx.notify();
                    }))
                    .child(icon_svg(
                        if self.labels_collapsed { "icons/chevron-right.svg" } else { "icons/chevron-down.svg" },
                        12.0,
                        theme.icon_muted,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .when(self.labels_collapsed, |el| {
                        el.items_center()
                            .gap(px(14.0))
                            .text_size(px(12.0))
                            .text_color(theme.text_subtle)
                            .when(has_owners, |e| e.child(format!("Owner ({})", item.owner_refs.len())))
                            .child(format!("Labels ({})", labels_vec.len()))
                            .child(format!("Annotations ({})", annos_vec.len()))
                    })
                    .when(!self.labels_collapsed, |el| {
                        let mut row = el;
                        if has_owners {
                            let mut owner_col = div()
                                .w(px(210.0))
                                .flex_shrink_0()
                                .pr(px(12.0))
                                .border_r_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(div().text_size(px(11.5)).text_color(theme.text_subtle).pb(px(2.0)).child("Owner"));
                            for (oi, oref) in item.owner_refs.iter().enumerate() {
                                let label = format!("{}: {}", oref.kind, oref.name);
                                if let Some(sp) = find_spec_by_kind(&oref.api_version, &oref.kind, &[]) {
                                    let oa = on_action.clone();
                                    let (ctx, ns, nm) = (self.context.clone(), self.namespace.clone(), oref.name.clone());
                                    owner_col = owner_col.child(
                                        div()
                                            .id(("gen-owner-lk", oi))
                                            .text_size(px(12.0))
                                            .text_color(theme.brand_400)
                                            .hover(|s| s.underline())
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |_, _, w, cx| {
                                                oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: ns.clone(), name: nm.clone(), spec: sp.clone() }, w, cx);
                                            }))
                                            .child(label),
                                    );
                                } else {
                                    owner_col = owner_col.child(div().text_size(px(12.0)).text_color(theme.text_default).child(label));
                                }
                            }
                            row = row.child(owner_col);
                        }

                        let mut l_col = div()
                            .flex_1()
                            .min_w_0()
                            .pr(px(12.0))
                            .when(has_owners, |e| e.pl(px(12.0)))
                            .border_r_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).pb(px(2.0)).child("Labels"));
                        if labels_vec.is_empty() {
                            l_col = l_col.child(div().text_size(px(12.0)).text_color(theme.text_placeholder).child("-"));
                        } else {
                            for (k, v) in labels_vec.iter().take(l_limit) {
                                l_col = l_col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(12.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(div().text_color(theme.text_default).child(format!("{k}:")))
                                        .child(div().text_color(theme.text_subtle).overflow_hidden().text_ellipsis().child(v.clone())),
                                );
                            }
                            if l_extra > 0 || (self.show_all_labels && labels_vec.len() > 3) {
                                l_col = l_col.child(
                                    div()
                                        .id("gen-labels-more")
                                        .pt(px(2.0))
                                        .text_size(px(11.5))
                                        .text_color(theme.text_subtle)
                                        .hover(|s| s.text_color(theme.text_default))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_all_labels = !this.show_all_labels;
                                            cx.notify();
                                        }))
                                        .child(if self.show_all_labels { "Show less".to_string() } else { format!("+{l_extra} more") }),
                                );
                            }
                        }

                        let mut a_col = div()
                            .flex_grow(1.4)
                            .flex_basis(px(0.0))
                            .min_w_0()
                            .pl(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).pb(px(2.0)).child("Annotations"));
                        if annos_vec.is_empty() {
                            a_col = a_col.child(div().text_size(px(12.0)).text_color(theme.text_placeholder).child("-"));
                        } else {
                            for (k, v) in annos_vec.iter().take(a_limit) {
                                a_col = a_col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(12.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(div().text_color(theme.text_default).child(format!("{k}:")))
                                        .child(div().text_color(theme.text_subtle).overflow_hidden().text_ellipsis().child(v.clone())),
                                );
                            }
                            if a_extra > 0 || (self.show_all_annotations && annos_vec.len() > 3) {
                                a_col = a_col.child(
                                    div()
                                        .id("gen-annos-more")
                                        .pt(px(2.0))
                                        .text_size(px(11.5))
                                        .text_color(theme.text_subtle)
                                        .hover(|s| s.text_color(theme.text_default))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_all_annotations = !this.show_all_annotations;
                                            cx.notify();
                                        }))
                                        .child(if self.show_all_annotations { "Show less".to_string() } else { format!("+{a_extra} more") }),
                                );
                            }
                        }

                        row.child(l_col).child(a_col)
                    }),
            );
        scroll = scroll.child(top_meta_box);

        let mut page_min_w: f32 = 0.0;

        // 2. Kind-specific Aptakube 1:1 borderless field grids & tables
        match self.spec.kind.as_str() {
            "Service" => {
                let svc_type = raw.pointer("/spec/type").and_then(|v| v.as_str()).unwrap_or("ClusterIP").to_string();
                let cluster_ips = raw
                    .pointer("/spec/clusterIPs")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .or_else(|| raw.pointer("/spec/clusterIP").and_then(|v| v.as_str()).map(String::from))
                    .unwrap_or_else(|| "-".to_string());
                let ext_ips = raw
                    .pointer("/status/loadBalancer/ingress")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.get("ip").or_else(|| x.get("hostname")).and_then(|v| v.as_str()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        raw.pointer("/spec/externalIPs")
                            .and_then(|v| v.as_array())
                            .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| raw.pointer("/spec/externalName").and_then(|v| v.as_str()).map(String::from))
                    .unwrap_or_else(|| "-".to_string());
                let sel_pairs: Vec<(String, String)> = raw
                    .pointer("/spec/selector")
                    .and_then(|v| v.as_object())
                    .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect())
                    .unwrap_or_default();
                let session_aff = raw.pointer("/spec/sessionAffinity").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let ext_tp = raw.pointer("/spec/externalTrafficPolicy").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let int_tp = raw.pointer("/spec/internalTrafficPolicy").and_then(|v| v.as_str()).unwrap_or("-").to_string();

                let sel_cell = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Selector"))
                    .child(if sel_pairs.is_empty() {
                        div().text_size(px(13.0)).text_color(theme.text_subtle).child("-").into_any_element()
                    } else {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(sel_pairs.into_iter().map(|(k, v)| {
                                div().flex().gap(px(4.0)).text_size(px(12.5))
                                    .child(div().text_color(theme.text_default).child(format!("{k}:")))
                                    .child(div().text_color(theme.text_subtle).child(v))
                            }))
                            .into_any_element()
                    });

                scroll = scroll.child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap(px(16.0))
                        .px(px(2.0))
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(node_grid_field("Type", svc_type, theme))
                                .child(sel_cell)
                                .child(node_grid_field("External IP", ext_ips, theme))
                                .child(node_grid_field("Cluster IP", cluster_ips, theme)),
                        )
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(node_grid_field("Session Affinity", session_aff, theme))
                                .child(node_grid_field("External Traffic Policy", ext_tp, theme))
                                .child(node_grid_field("Internal Traffic Policy", int_tp, theme))
                                .child(div().flex_1()),
                        ),
                );

                // Ports table with 1-click Port Forward
                if let Some(ports) = raw.pointer("/spec/ports").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
                    let mut ptable = div().flex().flex_col().w_full();
                    ptable = ptable.child(
                        div().flex().items_center().h(px(30.0)).border_b_1().border_color(theme.border_default).text_size(px(12.0)).text_color(theme.text_subtle)
                            .child(div().w(px(160.0)).flex_shrink_0().pr(px(8.0)).child("Name"))
                            .child(div().w(px(90.0)).flex_shrink_0().pr(px(8.0)).child("Port"))
                            .child(div().w(px(120.0)).flex_shrink_0().pr(px(8.0)).child("Target Port"))
                            .child(div().w(px(90.0)).flex_shrink_0().pr(px(8.0)).child("Protocol"))
                            .child(div().w(px(100.0)).flex_shrink_0().pr(px(8.0)).child("Node Port"))
                            .child(div().flex_1()),
                    );
                    for (i, p) in ports.iter().enumerate() {
                        let pname = p.get("name").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                        let port = p.get("port").and_then(|v| v.as_u64()).unwrap_or(0);
                        let tport = p.get("targetPort").map(json_scalar_to_string).unwrap_or_else(|| "-".to_string());
                        let proto = p.get("protocol").and_then(|v| v.as_str()).unwrap_or("TCP").to_string();
                        let nport = p.get("nodePort").and_then(|v| v.as_u64()).map(|n| n.to_string()).unwrap_or_else(|| "-".to_string());
                        let oa_pf = on_action.clone();
                        let (ctx, ns, nm) = (self.context.clone(), self.namespace.clone().unwrap_or_default(), self.name.clone());
                        ptable = ptable.child(
                            div().id(("svc-port-r", i)).flex().items_center().h(px(34.0)).border_b_1().border_color(theme.border_subtle).hover(|s| s.bg(theme.bg_hover)).text_size(px(12.5))
                                .child(div().w(px(160.0)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_default).child(pname))
                                .child(div().w(px(90.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_color(theme.text_default).child(port.to_string()))
                                .child(div().w(px(120.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_color(theme.text_muted).child(tport))
                                .child(div().w(px(90.0)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_subtle).child(proto))
                                .child(div().w(px(100.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_color(theme.text_subtle).child(nport))
                                .child(
                                    div().flex_1().flex().justify_end().child(
                                        btn_outline(gpui::SharedString::from(format!("svc-pf-{i}")), "Port Forward", theme)
                                            .h(px(26.0))
                                            .px(px(8.0))
                                            .text_size(px(12.0))
                                            .on_click(cx.listener(move |_, _, window, cx| {
                                                oa_pf(
                                                    DetailAction::OpenPortForward {
                                                        context: ctx.clone(),
                                                        namespace: ns.clone(),
                                                        kind: "Service".to_string(),
                                                        name: nm.clone(),
                                                        port: port as u16,
                                                    },
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                                ),
                        );
                    }
                    scroll = scroll.child(
                        div().w_full().flex_shrink_0().flex().flex_col().gap(px(8.0))
                            .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Ports"))
                            .child(ptable),
                    );
                }
            }
            "Secret" => {
                let sec_type = raw.get("type").and_then(|v| v.as_str()).unwrap_or("Opaque").to_string();
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().px(px(2.0))
                        .child(node_grid_field("Type", sec_type, theme)),
                );
                if let Some(data) = raw.get("data").and_then(|v| v.as_object()) {
                    let all_keys: Vec<String> = data.keys().cloned().collect();
                    let all_revealed = !all_keys.is_empty() && all_keys.iter().all(|k| self.revealed_secrets.contains(k));
                    let keys_for_toggle = all_keys.clone();
                    let mut sec_rows = div().flex().flex_col().gap(px(10.0)).w_full();
                    for (k, v) in data {
                        let raw_b64 = v.as_str().unwrap_or("").to_string();
                        let revealed = self.revealed_secrets.contains(k);
                        let decoded = BASE64
                            .decode(raw_b64.trim())
                            .ok()
                            .and_then(|b| String::from_utf8(b).ok())
                            .unwrap_or_else(|| raw_b64.clone());
                        let display_val = if revealed { decoded.clone() } else { "••••••••••••••••".to_string() };
                        let k_toggle = k.clone();
                        let k_copy = k.clone();
                        let oa_copy = on_action.clone();
                        sec_rows = sec_rows.child(
                            div()
                                .p(px(12.0))
                                .rounded(px(8.0))
                                .bg(theme.bg_default)
                                .border_1()
                                .border_color(theme.border_default)
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(div().text_size(px(12.5)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_strong).font_family(crate::theme::MONO_FONT).child(k.clone()))
                                        .child(
                                            div().flex().items_center().gap(px(4.0))
                                                .child(
                                                    btn_ghost(gpui::SharedString::from(format!("sec-rev-{k}")), theme)
                                                        .size(px(24.0))
                                                        .p_0()
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if !this.revealed_secrets.remove(&k_toggle) {
                                                                this.revealed_secrets.insert(k_toggle.clone());
                                                            }
                                                            cx.notify();
                                                        }))
                                                        .child(icon_svg(if revealed { "icons/eye-off.svg" } else { "icons/eye.svg" }, 13.5, theme.icon_muted)),
                                                )
                                                .child(
                                                    btn_ghost(gpui::SharedString::from(format!("sec-cpy-{k}")), theme)
                                                        .size(px(24.0))
                                                        .p_0()
                                                        .on_click(cx.listener(move |_, _, window, cx| {
                                                            cx.write_to_clipboard(ClipboardItem::new_string(decoded.clone()));
                                                            oa_copy(DetailAction::Toast { title: format!("Copied {k_copy}"), message: None, is_error: false }, window, cx);
                                                        }))
                                                        .child(icon_svg("icons/copy.svg", 13.0, theme.icon_muted)),
                                                ),
                                        ),
                                )
                                .child(div().font_family(crate::theme::MONO_FONT).text_size(px(12.0)).text_color(theme.text_muted).child(display_val)),
                        );
                    }
                    scroll = scroll.child(
                        div().w_full().flex_shrink_0().flex().flex_col().gap(px(10.0))
                            .child(
                                div().flex().items_center().justify_between()
                                    .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(format!("Data ({})", data.len())))
                                    .when(!all_keys.is_empty(), |el| {
                                        el.child(
                                            btn_outline("sec-toggle-all", if all_revealed { "Hide All" } else { "Decode All" }, theme)
                                                .h(px(26.0))
                                                .px(px(8.0))
                                                .text_size(px(12.0))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if all_revealed {
                                                        this.revealed_secrets.clear();
                                                    } else {
                                                        for k in &keys_for_toggle {
                                                            this.revealed_secrets.insert(k.clone());
                                                        }
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            )
                            .child(sec_rows),
                    );
                }
            }
            "ConfigMap" => {
                if let Some(data) = raw.get("data").and_then(|v| v.as_object()) {
                    let mut cm_rows = div().flex().flex_col().gap(px(10.0)).w_full();
                    for (k, v) in data {
                        let val_str = v.as_str().unwrap_or("").to_string();
                        let val_cpy = val_str.clone();
                        let k_cpy = k.clone();
                        let oa_copy = on_action.clone();
                        cm_rows = cm_rows.child(
                            div()
                                .p(px(12.0))
                                .rounded(px(8.0))
                                .bg(theme.bg_default)
                                .border_1()
                                .border_color(theme.border_default)
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(div().text_size(px(12.5)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_strong).font_family(crate::theme::MONO_FONT).child(k.clone()))
                                        .child(
                                            btn_ghost(gpui::SharedString::from(format!("cm-cpy-{k}")), theme)
                                                .size(px(24.0))
                                                .p_0()
                                                .on_click(cx.listener(move |_, _, window, cx| {
                                                    cx.write_to_clipboard(ClipboardItem::new_string(val_cpy.clone()));
                                                    oa_copy(DetailAction::Toast { title: format!("Copied {k_cpy}"), message: None, is_error: false }, window, cx);
                                                }))
                                                .child(icon_svg("icons/copy.svg", 13.0, theme.icon_muted)),
                                        ),
                                )
                                .child(div().font_family(crate::theme::MONO_FONT).text_size(px(12.0)).text_color(theme.text_muted).child(val_str)),
                        );
                    }
                    scroll = scroll.child(
                        div().w_full().flex_shrink_0().flex().flex_col().gap(px(10.0))
                            .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(format!("Data ({})", data.len())))
                            .child(cm_rows),
                    );
                }
                if let Some(bdata) = raw.get("binaryData").and_then(|v| v.as_object()).filter(|m| !m.is_empty()) {
                    scroll = scroll.child(
                        div().w_full().flex_shrink_0().flex().flex_col().gap(px(8.0))
                            .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(format!("Binary Data ({})", bdata.len())))
                            .child(
                                div().flex().flex_wrap().gap(px(6.0)).children(
                                    bdata.iter().map(|(k, v)| chip(format!("{k} ({} bytes b64)", v.as_str().map(|s| s.len()).unwrap_or(0)), theme)),
                                ),
                            ),
                    );
                }
            }
            "Ingress" => {
                let ing_class = raw
                    .pointer("/spec/ingressClassName")
                    .and_then(|v| v.as_str())
                    .or_else(|| item.annotations.get("kubernetes.io/ingress.class").map(|s| s.as_str()))
                    .unwrap_or("-")
                    .to_string();
                let lbs = raw
                    .pointer("/status/loadBalancer/ingress")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.get("ip").or_else(|| x.get("hostname")).and_then(|v| v.as_str()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let has_tls = raw.pointer("/spec/tls").and_then(|v| v.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
                let ports = if has_tls { "80, 443" } else { "80" }.to_string();

                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().items_start().gap(px(16.0)).px(px(2.0))
                        .child(node_grid_field("Ingress Class", ing_class, theme))
                        .child(node_grid_field("Load Balancers", lbs, theme))
                        .child(node_grid_field("Ports", ports, theme))
                        .child(div().flex_1()),
                );

                // Rules per Host
                if let Some(rules) = raw.pointer("/spec/rules").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
                    let svc_sp = find_spec_by_kind("v1", "Service", &[]).unwrap();
                    let mut rules_sec = div().w_full().flex_shrink_0().flex().flex_col().gap(px(14.0));
                    for (ri, r) in rules.iter().enumerate() {
                        let host = r.get("host").and_then(|v| v.as_str()).unwrap_or("*").to_string();
                        let mut ptable = div().flex().flex_col().w_full();
                        ptable = ptable.child(
                            div().flex().items_center().h(px(30.0)).border_b_1().border_color(theme.border_default).text_size(px(12.0)).text_color(theme.text_subtle)
                                .child(div().flex_1().min_w(px(180.0)).pr(px(8.0)).child("Path"))
                                .child(div().w(px(140.0)).flex_shrink_0().pr(px(8.0)).child("Path Type"))
                                .child(div().w(px(220.0)).flex_shrink_0().pr(px(8.0)).child("Backend Service"))
                                .child(div().w(px(100.0)).flex_shrink_0().child("Port")),
                        );
                        if let Some(paths) = r.pointer("/http/paths").and_then(|v| v.as_array()) {
                            for (pi, p) in paths.iter().enumerate() {
                                let path_str = p.get("path").and_then(|v| v.as_str()).unwrap_or("/").to_string();
                                let ptype = p.get("pathType").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                                let svc_nm = p.pointer("/backend/service/name").and_then(|v| v.as_str()).map(String::from);
                                let port_str = p
                                    .pointer("/backend/service/port/number")
                                    .or_else(|| p.pointer("/backend/service/port/name"))
                                    .map(json_scalar_to_string)
                                    .unwrap_or_else(|| "-".to_string());
                                let svc_el = if let Some(ref sn) = svc_nm {
                                    let oa = on_action.clone();
                                    let (ctx, ns, nm, sp) = (self.context.clone(), self.namespace.clone(), sn.clone(), svc_sp.clone());
                                    div()
                                        .id(("ing-svc-lk", ri * 100 + pi))
                                        .w(px(220.0))
                                        .flex_shrink_0()
                                        .pr(px(8.0))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_color(theme.brand_400)
                                        .hover(|s| s.underline())
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_, _, w, cx| {
                                            oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: ns.clone(), name: nm.clone(), spec: sp.clone() }, w, cx);
                                        }))
                                        .child(sn.clone())
                                        .into_any_element()
                                } else {
                                    div().w(px(220.0)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_subtle).child("-").into_any_element()
                                };
                                ptable = ptable.child(
                                    div().flex().items_center().h(px(32.0)).border_b_1().border_color(theme.border_subtle).text_size(px(12.5))
                                        .child(div().flex_1().min_w(px(180.0)).pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_color(theme.text_default).child(path_str))
                                        .child(div().w(px(140.0)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_subtle).child(ptype))
                                        .child(svc_el)
                                        .child(div().w(px(100.0)).flex_shrink_0().font_family(crate::theme::MONO_FONT).text_color(theme.text_muted).child(port_str)),
                                );
                            }
                        }
                        rules_sec = rules_sec.child(
                            div().flex().flex_col().gap(px(6.0))
                                .child(div().text_size(px(14.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(format!("Host: {host}")))
                                .child(ptable),
                        );
                    }
                    scroll = scroll.child(rules_sec);
                }

                // TLS Secrets
                if let Some(tls_arr) = raw.pointer("/spec/tls").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
                    let sec_sp = find_spec_by_kind("v1", "Secret", &[]).unwrap();
                    let mut tls_col = div().w_full().flex_shrink_0().flex().flex_col().gap(px(8.0))
                        .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("TLS"));
                    for (ti, t) in tls_arr.iter().enumerate() {
                        let hosts = t.get("hosts").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_else(|| "*".to_string());
                        let sname = t.get("secretName").and_then(|v| v.as_str()).map(String::from);
                        let mut r = div().flex().items_center().gap(px(12.0)).text_size(px(12.5))
                            .child(div().text_color(theme.text_default).child(hosts));
                        if let Some(sn) = sname {
                            let oa = on_action.clone();
                            let (ctx, ns, nm, sp) = (self.context.clone(), self.namespace.clone(), sn.clone(), sec_sp.clone());
                            r = r.child(
                                div().id(("ing-tls-lk", ti)).text_color(theme.brand_400).hover(|s| s.underline()).cursor_pointer()
                                    .on_click(cx.listener(move |_, _, w, cx| {
                                        oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: ns.clone(), name: nm.clone(), spec: sp.clone() }, w, cx);
                                    }))
                                    .child(format!("Secret: {sn}")),
                            );
                        }
                        tls_col = tls_col.child(r);
                    }
                    scroll = scroll.child(tls_col);
                }
            }
            "PersistentVolumeClaim" => {
                let vol_name = raw.pointer("/spec/volumeName").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from);
                let phase = raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let cap = raw.pointer("/status/capacity/storage").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let req = raw.pointer("/spec/resources/requests/storage").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let modes = raw.pointer("/spec/accessModes").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty()).unwrap_or_else(|| "-".to_string());
                let vmode = raw.pointer("/spec/volumeMode").and_then(|v| v.as_str()).unwrap_or("Filesystem").to_string();
                let sc = raw.pointer("/spec/storageClassName").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from);
                let (_, _, p_color, _) = theme.severity_colors(item.severity);

                let vol_cell = if let Some(vn) = vol_name {
                    let oa = on_action.clone();
                    let (ctx, nm) = (self.context.clone(), vn.clone());
                    let pv_sp = find_spec_by_kind("v1", "PersistentVolume", &[]).unwrap();
                    div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Volume"))
                        .child(
                            div().id("pvc-pv-lk").text_size(px(13.0)).text_color(theme.brand_400).hover(|s| s.underline()).cursor_pointer().overflow_hidden().text_ellipsis()
                                .on_click(cx.listener(move |_, _, w, cx| {
                                    oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: None, name: nm.clone(), spec: pv_sp.clone() }, w, cx);
                                }))
                                .child(vn),
                        )
                } else {
                    node_grid_field("Volume", "-".to_string(), theme)
                };

                let sc_cell = if let Some(scn) = sc {
                    if let Some(sc_sp) = find_spec_by_kind("storage.k8s.io/v1", "StorageClass", &[]) {
                        let oa = on_action.clone();
                        let (ctx, nm) = (self.context.clone(), scn.clone());
                        div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Storage Class"))
                            .child(
                                div().id("pvc-sc-lk").text_size(px(13.0)).text_color(theme.brand_400).hover(|s| s.underline()).cursor_pointer()
                                    .on_click(cx.listener(move |_, _, w, cx| {
                                        oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: None, name: nm.clone(), spec: sc_sp.clone() }, w, cx);
                                    }))
                                    .child(scn),
                            )
                    } else {
                        node_grid_field("Storage Class", scn, theme)
                    }
                } else {
                    node_grid_field("Storage Class", "-".to_string(), theme)
                };

                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().flex_col().gap(px(16.0)).px(px(2.0))
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(vol_cell)
                                .child(
                                    div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Phase"))
                                        .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(p_color).child(phase)),
                                )
                                .child(node_grid_field("Capacity", cap, theme))
                                .child(node_grid_field("Access Modes", modes, theme)),
                        )
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(node_grid_field("Requested", req, theme))
                                .child(node_grid_field("Volume Mode", vmode, theme))
                                .child(sc_cell)
                                .child(div().flex_1()),
                        ),
                );
            }
            "PersistentVolume" => {
                let claim_ns = raw.pointer("/spec/claimRef/namespace").and_then(|v| v.as_str()).map(String::from);
                let claim_nm = raw.pointer("/spec/claimRef/name").and_then(|v| v.as_str()).map(String::from);
                let phase = raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let cap = raw.pointer("/spec/capacity/storage").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let modes = raw.pointer("/spec/accessModes").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty()).unwrap_or_else(|| "-".to_string());
                let reclaim = raw.pointer("/spec/persistentVolumeReclaimPolicy").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let vmode = raw.pointer("/spec/volumeMode").and_then(|v| v.as_str()).unwrap_or("Filesystem").to_string();
                let sc = raw.pointer("/spec/storageClassName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let reason = raw.pointer("/status/reason").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from);
                let msg = raw.pointer("/status/message").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from);
                let (_, _, p_color, _) = theme.severity_colors(item.severity);

                let claim_cell = if let Some(cn) = claim_nm {
                    let label = match &claim_ns {
                        Some(ns) => format!("{ns}/{cn}"),
                        None => cn.clone(),
                    };
                    let oa = on_action.clone();
                    let (ctx, ns, nm) = (self.context.clone(), claim_ns, cn);
                    let pvc_sp = find_spec_by_kind("v1", "PersistentVolumeClaim", &[]).unwrap();
                    div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Claim"))
                        .child(
                            div().id("pv-pvc-lk").text_size(px(13.0)).text_color(theme.brand_400).hover(|s| s.underline()).cursor_pointer().overflow_hidden().text_ellipsis()
                                .on_click(cx.listener(move |_, _, w, cx| {
                                    oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: ns.clone(), name: nm.clone(), spec: pvc_sp.clone() }, w, cx);
                                }))
                                .child(label),
                        )
                } else {
                    node_grid_field("Claim", "-".to_string(), theme)
                };

                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().flex_col().gap(px(16.0)).px(px(2.0))
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(claim_cell)
                                .child(
                                    div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Phase"))
                                        .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(p_color).child(phase)),
                                )
                                .child(node_grid_field("Capacity", cap, theme))
                                .child(node_grid_field("Access Modes", modes, theme)),
                        )
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(node_grid_field("Reclaim Policy", reclaim, theme))
                                .child(node_grid_field("Volume Mode", vmode, theme))
                                .child(node_grid_field("Storage Class", sc, theme))
                                .child(div().flex_1()),
                        )
                        .when(reason.is_some() || msg.is_some(), |el| {
                            el.child(
                                div().flex().items_start().gap(px(16.0))
                                    .child(node_grid_field("Reason", reason.unwrap_or_else(|| "-".into()), theme))
                                    .child(node_grid_field("Message", msg.unwrap_or_else(|| "-".into()), theme)),
                            )
                        }),
                );
            }
            "HorizontalPodAutoscaler" => {
                let tk = raw.pointer("/spec/scaleTargetRef/kind").and_then(|v| v.as_str()).unwrap_or("");
                let tn = raw.pointer("/spec/scaleTargetRef/name").and_then(|v| v.as_str()).unwrap_or("-");
                let tav = raw.pointer("/spec/scaleTargetRef/apiVersion").and_then(|v| v.as_str()).unwrap_or("apps/v1");
                let min_r = raw.pointer("/spec/minReplicas").and_then(|v| v.as_i64()).unwrap_or(1);
                let max_r = raw.pointer("/spec/maxReplicas").and_then(|v| v.as_i64()).unwrap_or(1);
                let cur_r = raw.pointer("/status/currentReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let des_r = raw.pointer("/status/desiredReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let (_, _, st_color, _) = theme.severity_colors(item.severity);

                let target_cell = if let Some(tsp) = find_spec_by_kind(tav, tk, &[]) {
                    let oa = on_action.clone();
                    let (ctx, ns, nm) = (self.context.clone(), self.namespace.clone(), tn.to_string());
                    div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Scale Target"))
                        .child(
                            div().id("hpa-target-lk").text_size(px(13.0)).text_color(theme.brand_400).hover(|s| s.underline()).cursor_pointer()
                                .on_click(cx.listener(move |_, _, w, cx| {
                                    oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: ns.clone(), name: nm.clone(), spec: tsp.clone() }, w, cx);
                                }))
                                .child(format!("{tk}/{tn}")),
                        )
                } else {
                    node_grid_field("Scale Target", format!("{tk}/{tn}"), theme)
                };

                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().items_start().gap(px(16.0)).px(px(2.0))
                        .child(
                            div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                                .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Status"))
                                .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(st_color).child(item.status_text.clone())),
                        )
                        .child(target_cell)
                        .child(node_grid_field("Min / Max Pods", format!("{min_r} / {max_r}"), theme))
                        .child(node_grid_field("Current / Desired Replicas", format!("{cur_r} / {des_r}"), theme)),
                );

                if let Some(metrics) = raw.pointer("/spec/metrics").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
                    let cur_metrics = raw.pointer("/status/currentMetrics").and_then(|v| v.as_array());
                    let mut mtable = div().flex().flex_col().w_full();
                    mtable = mtable.child(
                        div().flex().items_center().h(px(30.0)).border_b_1().border_color(theme.border_default).text_size(px(12.0)).text_color(theme.text_subtle)
                            .child(div().w(px(140.0)).flex_shrink_0().pr(px(8.0)).child("Type"))
                            .child(div().w(px(200.0)).flex_shrink_0().pr(px(8.0)).child("Metric"))
                            .child(div().w(px(160.0)).flex_shrink_0().pr(px(8.0)).child("Target"))
                            .child(div().flex_1().child("Current")),
                    );
                    for (mi, m) in metrics.iter().enumerate() {
                        let mtype = m.get("type").and_then(|v| v.as_str()).unwrap_or("-");
                        let mname = m.pointer("/resource/name")
                            .or_else(|| m.pointer("/pods/metric/name"))
                            .or_else(|| m.pointer("/object/metric/name"))
                            .or_else(|| m.pointer("/external/metric/name"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("-");
                        let target_val = m.pointer("/resource/target/averageUtilization").map(|v| format!("{}%", json_scalar_to_string(v)))
                            .or_else(|| m.pointer("/resource/target/averageValue").map(json_scalar_to_string))
                            .or_else(|| m.pointer("/pods/target/averageValue").map(json_scalar_to_string))
                            .or_else(|| m.pointer("/external/target/averageValue").map(json_scalar_to_string))
                            .or_else(|| m.pointer("/external/target/value").map(json_scalar_to_string))
                            .unwrap_or_else(|| "-".to_string());
                        let cur_val = cur_metrics.and_then(|arr| arr.get(mi)).and_then(|cm| {
                            cm.pointer("/resource/current/averageUtilization").map(|v| format!("{}%", json_scalar_to_string(v)))
                                .or_else(|| cm.pointer("/resource/current/averageValue").map(json_scalar_to_string))
                                .or_else(|| cm.pointer("/pods/current/averageValue").map(json_scalar_to_string))
                                .or_else(|| cm.pointer("/external/current/averageValue").map(json_scalar_to_string))
                        }).unwrap_or_else(|| "-".to_string());
                        mtable = mtable.child(
                            div().flex().items_center().h(px(32.0)).border_b_1().border_color(theme.border_subtle).text_size(px(12.5))
                                .child(div().w(px(140.0)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_default).child(mtype.to_string()))
                                .child(div().w(px(200.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_color(theme.text_default).child(mname.to_string()))
                                .child(div().w(px(160.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_color(theme.text_muted).child(target_val))
                                .child(div().flex_1().font_family(crate::theme::MONO_FONT).text_color(theme.brand_400).child(cur_val)),
                        );
                    }
                    scroll = scroll.child(
                        div().w_full().flex_shrink_0().flex().flex_col().gap(px(8.0))
                            .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Metrics"))
                            .child(mtable),
                    );
                }
            }
            "PodDisruptionBudget" => {
                let policy = if let Some(ma) = raw.pointer("/spec/minAvailable") {
                    format!("minAvailable: {}", json_scalar_to_string(ma))
                } else if let Some(mu) = raw.pointer("/spec/maxUnavailable") {
                    format!("maxUnavailable: {}", json_scalar_to_string(mu))
                } else {
                    "-".to_string()
                };
                let allowed = raw.pointer("/status/disruptionsAllowed").and_then(|v| v.as_i64()).unwrap_or(0);
                let cur_h = raw.pointer("/status/currentHealthy").and_then(|v| v.as_i64()).unwrap_or(0);
                let des_h = raw.pointer("/status/desiredHealthy").and_then(|v| v.as_i64()).unwrap_or(0);
                let exp_p = raw.pointer("/status/expectedPods").and_then(|v| v.as_i64()).unwrap_or(0);
                let sel_str = raw
                    .pointer("/spec/selector/matchLabels")
                    .and_then(|v| v.as_object())
                    .map(|m| m.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let (_, _, st_color, _) = theme.severity_colors(item.severity);
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().flex_col().gap(px(16.0)).px(px(2.0))
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(
                                    div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Status"))
                                        .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(st_color).child(item.status_text.clone())),
                                )
                                .child(node_grid_field("Policy", policy, theme))
                                .child(node_grid_field("Disruptions Allowed", allowed.to_string(), theme))
                                .child(node_grid_field("Healthy / Desired / Expected", format!("{cur_h} / {des_h} / {exp_p}"), theme)),
                        )
                        .child(node_grid_field("Pod Selector", sel_str, theme)),
                );
            }
            "NetworkPolicy" => {
                let ptypes = raw.pointer("/spec/policyTypes").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty()).unwrap_or_else(|| "-".to_string());
                let sel_str = raw
                    .pointer("/spec/podSelector/matchLabels")
                    .and_then(|v| v.as_object())
                    .map(|m| m.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "All pods in namespace".to_string());
                let ing_cnt = raw.pointer("/spec/ingress").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                let eg_cnt = raw.pointer("/spec/egress").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().items_start().gap(px(16.0)).px(px(2.0))
                        .child(node_grid_field("Policy Types", ptypes, theme))
                        .child(node_grid_field("Pod Selector", sel_str, theme))
                        .child(node_grid_field("Ingress Rules", ing_cnt.to_string(), theme))
                        .child(node_grid_field("Egress Rules", eg_cnt.to_string(), theme)),
                );
            }
            "ServiceAccount" => {
                let automount = raw.get("automountServiceAccountToken").and_then(|v| v.as_bool()).map(|b| if b { "Yes" } else { "No" }).unwrap_or("Default").to_string();
                let pull_secs: Vec<String> = raw.get("imagePullSecrets").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.get("name").and_then(|v| v.as_str()).map(String::from)).collect()).unwrap_or_default();
                let secs: Vec<String> = raw.get("secrets").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.get("name").and_then(|v| v.as_str()).map(String::from)).collect()).unwrap_or_default();
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().items_start().gap(px(16.0)).px(px(2.0))
                        .child(node_grid_field("Automount Token", automount, theme))
                        .child(node_grid_field("Image Pull Secrets", if pull_secs.is_empty() { "-".into() } else { pull_secs.join(", ") }, theme))
                        .child(node_grid_field("Secrets", if secs.is_empty() { "-".into() } else { secs.join(", ") }, theme))
                        .child(div().flex_1()),
                );
            }
            "EndpointSlice" => {
                let addr_type = raw.get("addressType").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                scroll = scroll.child(div().w_full().flex_shrink_0().px(px(2.0)).child(node_grid_field("Address Type", addr_type, theme)));
                if let Some(ports) = raw.get("ports").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
                    let mut ptable = div().flex().flex_col().w_full();
                    ptable = ptable.child(
                        div().flex().items_center().h(px(30.0)).border_b_1().border_color(theme.border_default).text_size(px(12.0)).text_color(theme.text_subtle)
                            .child(div().w(px(160.0)).flex_shrink_0().child("Name"))
                            .child(div().w(px(100.0)).flex_shrink_0().child("Port"))
                            .child(div().flex_1().child("Protocol")),
                    );
                    for p in ports {
                        ptable = ptable.child(
                            div().flex().items_center().h(px(30.0)).border_b_1().border_color(theme.border_subtle).text_size(px(12.5))
                                .child(div().w(px(160.0)).flex_shrink_0().text_color(theme.text_default).child(p.get("name").and_then(|v| v.as_str()).unwrap_or("-").to_string()))
                                .child(div().w(px(100.0)).flex_shrink_0().font_family(crate::theme::MONO_FONT).text_color(theme.text_default).child(p.get("port").map(json_scalar_to_string).unwrap_or_else(|| "-".into())))
                                .child(div().flex_1().text_color(theme.text_subtle).child(p.get("protocol").and_then(|v| v.as_str()).unwrap_or("TCP").to_string())),
                        );
                    }
                    scroll = scroll.child(
                        div().w_full().flex_shrink_0().flex().flex_col().gap(px(8.0))
                            .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Ports"))
                            .child(ptable),
                    );
                }
                if let Some(eps) = raw.get("endpoints").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
                    let mut etable = div().flex().flex_col().w_full();
                    etable = etable.child(
                        div().flex().items_center().h(px(30.0)).border_b_1().border_color(theme.border_default).text_size(px(12.0)).text_color(theme.text_subtle)
                            .child(div().w(px(180.0)).flex_shrink_0().pr(px(8.0)).child("Addresses"))
                            .child(div().w(px(80.0)).flex_shrink_0().pr(px(8.0)).child("Ready"))
                            .child(div().w(px(180.0)).flex_shrink_0().pr(px(8.0)).child("Node"))
                            .child(div().flex_1().child("Target")),
                    );
                    for ep in eps {
                        let addrs = ep.get("addresses").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_else(|| "-".into());
                        let ready = ep.pointer("/conditions/ready").and_then(|v| v.as_bool()).unwrap_or(true);
                        let node = ep.get("nodeName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                        let target = ep.pointer("/targetRef/name").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                        etable = etable.child(
                            div().flex().items_center().h(px(32.0)).border_b_1().border_color(theme.border_subtle).text_size(px(12.5))
                                .child(div().w(px(180.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_color(theme.text_default).child(addrs))
                                .child(div().w(px(80.0)).flex_shrink_0().pr(px(8.0)).text_color(if ready { theme.success_text } else { theme.warning_text }).child(if ready { "True" } else { "False" }))
                                .child(div().w(px(180.0)).flex_shrink_0().pr(px(8.0)).overflow_hidden().text_ellipsis().text_color(theme.text_muted).child(node))
                                .child(div().flex_1().overflow_hidden().text_ellipsis().text_color(theme.text_default).child(target)),
                        );
                    }
                    scroll = scroll.child(
                        div().w_full().flex_shrink_0().flex().flex_col().gap(px(8.0))
                            .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Endpoints"))
                            .child(etable),
                    );
                }
            }
            "ResourceQuota" => {
                let hard_map = raw.pointer("/status/hard").or_else(|| raw.pointer("/spec/hard")).and_then(|v| v.as_object());
                let used_map = raw.pointer("/status/used").and_then(|v| v.as_object());
                if let Some(hard) = hard_map.filter(|m| !m.is_empty()) {
                    let mut qtable = div().flex().flex_col().w_full();
                    qtable = qtable.child(
                        div().flex().items_center().h(px(30.0)).border_b_1().border_color(theme.border_default).text_size(px(12.0)).text_color(theme.text_subtle)
                            .child(div().w(px(240.0)).flex_shrink_0().pr(px(8.0)).child("Resource"))
                            .child(div().w(px(130.0)).flex_shrink_0().pr(px(8.0)).child("Used"))
                            .child(div().flex_1().child("Hard")),
                    );
                    for (k, hv) in hard {
                        let hs = json_scalar_to_string(hv);
                        let us = used_map.and_then(|u| u.get(k)).map(json_scalar_to_string).unwrap_or_else(|| "0".to_string());
                        qtable = qtable.child(
                            div().flex().items_center().h(px(32.0)).border_b_1().border_color(theme.border_subtle).text_size(px(12.5))
                                .child(div().w(px(240.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_color(theme.text_default).child(k.clone()))
                                .child(div().w(px(130.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_color(theme.brand_400).child(us))
                                .child(div().flex_1().font_family(crate::theme::MONO_FONT).text_color(theme.text_muted).child(hs)),
                        );
                    }
                    scroll = scroll.child(
                        div().w_full().flex_shrink_0().flex().flex_col().gap(px(8.0))
                            .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Quotas"))
                            .child(qtable),
                    );
                }
            }
            "PriorityClass" => {
                let val = raw.get("value").and_then(|v| v.as_i64()).map(|n| n.to_string()).unwrap_or_else(|| "-".into());
                let gdef = raw.get("globalDefault").and_then(|v| v.as_bool()).unwrap_or(false);
                let preempt = raw.get("preemptionPolicy").and_then(|v| v.as_str()).unwrap_or("PreemptLowerPriority").to_string();
                let desc = raw.get("description").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("-").to_string();
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().flex_col().gap(px(14.0)).px(px(2.0))
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(node_grid_field("Value", val, theme))
                                .child(node_grid_field("Global Default", if gdef { "Yes".into() } else { "No".into() }, theme))
                                .child(node_grid_field("Preemption Policy", preempt, theme))
                                .child(div().flex_1()),
                        )
                        .child(node_grid_field("Description", desc, theme)),
                );
            }
            "Namespace" => {
                let phase = raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("Active").to_string();
                let (_, _, p_color, _) = theme.severity_colors(item.severity);
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().px(px(2.0))
                        .child(
                            div().flex().flex_col().gap(px(3.0))
                                .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Status"))
                                .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(p_color).child(phase)),
                        ),
                );
            }
            "CustomResourceDefinition" => {
                let grp = raw.pointer("/spec/group").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let kind = raw.pointer("/spec/names/kind").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let scope = raw.pointer("/spec/scope").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let shorts = raw.pointer("/spec/names/shortNames").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty()).unwrap_or_else(|| "-".into());
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().items_start().gap(px(16.0)).px(px(2.0))
                        .child(node_grid_field("Group", grp, theme))
                        .child(node_grid_field("Kind", kind, theme))
                        .child(node_grid_field("Scope", scope, theme))
                        .child(node_grid_field("Short Names", shorts, theme)),
                );
                if let Some(vers) = raw.pointer("/spec/versions").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
                    let mut vtable = div().flex().flex_col().w_full();
                    vtable = vtable.child(
                        div().flex().items_center().h(px(30.0)).border_b_1().border_color(theme.border_default).text_size(px(12.0)).text_color(theme.text_subtle)
                            .child(div().w(px(140.0)).flex_shrink_0().child("Name"))
                            .child(div().w(px(90.0)).flex_shrink_0().child("Served"))
                            .child(div().w(px(90.0)).flex_shrink_0().child("Storage"))
                            .child(div().flex_1().child("Deprecated")),
                    );
                    for v in vers {
                        let vn = v.get("name").and_then(|x| x.as_str()).unwrap_or("-").to_string();
                        let served = v.get("served").and_then(|x| x.as_bool()).unwrap_or(false);
                        let storage = v.get("storage").and_then(|x| x.as_bool()).unwrap_or(false);
                        let depr = v.get("deprecated").and_then(|x| x.as_bool()).unwrap_or(false);
                        vtable = vtable.child(
                            div().flex().items_center().h(px(32.0)).border_b_1().border_color(theme.border_subtle).text_size(px(12.5))
                                .child(div().w(px(140.0)).flex_shrink_0().font_family(crate::theme::MONO_FONT).text_color(theme.text_default).child(vn))
                                .child(div().w(px(90.0)).flex_shrink_0().text_color(if served { theme.success_text } else { theme.text_subtle }).child(if served { "Yes" } else { "No" }))
                                .child(div().w(px(90.0)).flex_shrink_0().text_color(if storage { theme.brand_400 } else { theme.text_subtle }).child(if storage { "Yes" } else { "No" }))
                                .child(div().flex_1().text_color(if depr { theme.warning_text } else { theme.text_subtle }).child(if depr { "Yes" } else { "No" })),
                        );
                    }
                    scroll = scroll.child(
                        div().w_full().flex_shrink_0().flex().flex_col().gap(px(8.0))
                            .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Versions"))
                            .child(vtable),
                    );
                }
            }
            "VolumeAttachment" => {
                let attached = raw.pointer("/status/attached").and_then(|v| v.as_bool()).unwrap_or(false);
                let attacher = raw.pointer("/spec/attacher").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let node_nm = raw.pointer("/spec/nodeName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let pv_nm = raw.pointer("/spec/source/persistentVolumeName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().items_start().gap(px(16.0)).px(px(2.0))
                        .child(node_grid_field("Attached", if attached { "Yes".into() } else { "No".into() }, theme))
                        .child(node_grid_field("Attacher", attacher, theme))
                        .child(node_grid_field("Node", node_nm, theme))
                        .child(node_grid_field("Volume", pv_nm, theme)),
                );
            }
            "Release" if self.spec.is_helm_virtual => {
                if let Some(info) = decode_helm_release_secret(&raw) {
                    let (_, _, st_color, _) = theme.severity_colors(item.severity);
                    scroll = scroll.child(
                        div().w_full().flex_shrink_0().flex().flex_col().gap(px(16.0)).px(px(2.0))
                            .child(
                                div().flex().items_start().gap(px(16.0))
                                    .child(
                                        div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Status"))
                                            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(st_color).child(info.status)),
                                    )
                                    .child(node_grid_field("Chart", format!("{}-{}", info.chart_name, info.chart_version), theme))
                                    .child(node_grid_field("App Version", info.app_version, theme))
                                    .child(node_grid_field("Revision", info.version.to_string(), theme)),
                            )
                            .when(!info.notes.is_empty(), |el| {
                                el.child(
                                    div().flex().flex_col().gap(px(8.0))
                                        .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Notes"))
                                        .child(
                                            div()
                                                .p(px(12.0))
                                                .rounded(px(8.0))
                                                .bg(theme.bg_default)
                                                .border_1()
                                                .border_color(theme.border_default)
                                                .font_family(crate::theme::MONO_FONT)
                                                .text_size(px(12.0))
                                                .text_color(theme.text_muted)
                                                .child(info.notes),
                                        ),
                                )
                            }),
                    );
                }
            }
            "Application" if self.spec.group == "argoproj.io" => {
                let project = raw.pointer("/spec/project").and_then(|v| v.as_str()).unwrap_or("default").to_string();
                let sync_st = raw.pointer("/status/sync/status").and_then(|v| v.as_str()).unwrap_or("Unknown").to_string();
                let health_st = raw.pointer("/status/health/status").and_then(|v| v.as_str()).unwrap_or("Unknown").to_string();
                let repo = raw.pointer("/spec/source/repoURL").or_else(|| raw.pointer("/spec/sources/0/repoURL")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let path = raw.pointer("/spec/source/path").or_else(|| raw.pointer("/spec/sources/0/path")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let rev = raw.pointer("/spec/source/targetRevision").or_else(|| raw.pointer("/spec/sources/0/targetRevision")).and_then(|v| v.as_str()).unwrap_or("HEAD").to_string();
                let dest_ns = raw.pointer("/spec/destination/namespace").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let dest_srv = raw.pointer("/spec/destination/server").or_else(|| raw.pointer("/spec/destination/name")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let auto_sync = if raw.pointer("/spec/syncPolicy/automated").is_some() { "Enabled" } else { "Manual" };
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().flex_col().gap(px(16.0)).px(px(2.0))
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(node_grid_field("Project", project, theme))
                                .child(node_grid_field("Sync Status", sync_st, theme))
                                .child(node_grid_field("Health Status", health_st, theme))
                                .child(node_grid_field("Auto-Sync", auto_sync.to_string(), theme)),
                        )
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(node_grid_field("Revision", rev, theme))
                                .child(node_grid_field("Path", path, theme))
                                .child(node_grid_field("Destination", format!("{dest_srv} ({dest_ns})"), theme))
                                .child(node_grid_field("Repository", repo, theme)),
                        ),
                );
            }
            "Kustomization" | "HelmRelease" | "GitRepository" | "HelmRepository"
                if self.spec.group.ends_with(".fluxcd.io") =>
            {
                let interval = raw.pointer("/spec/interval").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let suspended = raw.pointer("/spec/suspend").and_then(|v| v.as_bool()).unwrap_or(false);
                let last_rev = raw.pointer("/status/lastAppliedRevision").or_else(|| raw.pointer("/status/artifact/revision")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let url_or_src = raw
                    .pointer("/spec/url")
                    .or_else(|| raw.pointer("/spec/sourceRef/name"))
                    .or_else(|| raw.pointer("/spec/chart/spec/chart"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("-")
                    .to_string();
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().items_start().gap(px(16.0)).px(px(2.0))
                        .child(node_grid_field("Source / Chart", url_or_src, theme))
                        .child(node_grid_field("Interval", interval, theme))
                        .child(node_grid_field("Suspended", if suspended { "Yes".into() } else { "No".into() }, theme))
                        .child(node_grid_field("Last Revision", last_rev, theme)),
                );
            }
            "Certificate" if self.spec.group == "cert-manager.io" => {
                let secret = raw.pointer("/spec/secretName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let issuer = raw.pointer("/spec/issuerRef/name").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let not_before = raw.pointer("/status/notBefore").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let not_after = raw.pointer("/status/notAfter").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let dns = raw
                    .pointer("/spec/dnsNames")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .unwrap_or_else(|| "-".to_string());
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().flex_col().gap(px(16.0)).px(px(2.0))
                        .child(
                            div().flex().items_start().gap(px(16.0))
                                .child(node_grid_field("Secret Name", secret, theme))
                                .child(node_grid_field("Issuer", issuer, theme))
                                .child(node_grid_field("Not Before", not_before, theme))
                                .child(node_grid_field("Expires", not_after, theme)),
                        )
                        .child(node_grid_field("DNS Names", dns, theme)),
                );
            }
            "ExternalSecret" if self.spec.group == "external-secrets.io" => {
                let store = raw.pointer("/spec/secretStoreRef/name").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let store_kind = raw.pointer("/spec/secretStoreRef/kind").and_then(|v| v.as_str()).unwrap_or("SecretStore").to_string();
                let target = raw.pointer("/spec/target/name").and_then(|v| v.as_str()).unwrap_or(&self.name).to_string();
                let refresh = raw.pointer("/spec/refreshInterval").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().items_start().gap(px(16.0)).px(px(2.0))
                        .child(node_grid_field("Secret Store", format!("{store_kind}/{store}"), theme))
                        .child(node_grid_field("Target Secret", target, theme))
                        .child(node_grid_field("Refresh Interval", refresh, theme))
                        .child(div().flex_1()),
                );
            }
            "Gateway" | "HTTPRoute" | "GRPCRoute" | "TLSRoute" | "TCPRoute"
                if self.spec.group == "gateway.networking.k8s.io" =>
            {
                let class_name = raw.pointer("/spec/gatewayClassName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let hosts = raw
                    .pointer("/spec/hostnames")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                    .unwrap_or_else(|| "-".to_string());
                let parents = raw
                    .pointer("/spec/parentRefs")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|p| p.get("name").and_then(|v| v.as_str())).collect::<Vec<_>>().join(", "))
                    .unwrap_or_else(|| "-".to_string());
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().items_start().gap(px(16.0)).px(px(2.0))
                        .when(self.spec.kind == "Gateway", |el| el.child(node_grid_field("Gateway Class", class_name, theme)))
                        .when(self.spec.kind != "Gateway", |el| {
                            el.child(node_grid_field("Hostnames", hosts, theme))
                                .child(node_grid_field("Parent Gateways", parents, theme))
                        }),
                );
            }
            _ => {
                scroll = scroll.child(
                    div().w_full().flex_shrink_0().flex().items_start().gap(px(16.0)).px(px(2.0))
                        .child(node_grid_field("API Version", item.api_version.clone(), theme))
                        .child(node_grid_field("Kind", self.spec.kind.clone(), theme))
                        .child(node_grid_field("UID", item.uid.clone(), theme))
                        .child(div().flex_1()),
                );
            }
        }

        // 3. Universal Aptakube-style Status Conditions section
        if let Some(conds) = raw.pointer("/status/conditions").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
            let mut ctable = div().flex().flex_col().w_full();
            ctable = ctable.child(
                div().flex().items_center().h(px(30.0)).border_b_1().border_color(theme.border_default).text_size(px(12.0)).text_color(theme.text_subtle)
                    .child(div().w(px(180.0)).flex_shrink_0().pr(px(8.0)).child("Type"))
                    .child(div().w(px(80.0)).flex_shrink_0().pr(px(8.0)).child("Status"))
                    .child(div().w(px(180.0)).flex_shrink_0().pr(px(8.0)).child("Reason"))
                    .child(div().flex_1().child("Message")),
            );
            for c in conds {
                let ctype = c.get("type").and_then(|v| v.as_str()).unwrap_or("-");
                let cstatus = c.get("status").and_then(|v| v.as_str()).unwrap_or("-");
                let reason = c.get("reason").and_then(|v| v.as_str()).unwrap_or("-");
                let msg = c.get("message").and_then(|v| v.as_str()).unwrap_or("-");
                let st_col = match cstatus {
                    "True" => theme.success_text,
                    "False" => theme.danger_text,
                    _ => theme.warning_text,
                };
                ctable = ctable.child(
                    div().flex().items_start().py(px(7.0)).border_b_1().border_color(theme.border_subtle).text_size(px(12.5))
                        .child(div().w(px(180.0)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_default).child(ctype.to_string()))
                        .child(div().w(px(80.0)).flex_shrink_0().pr(px(8.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(st_col).child(cstatus.to_string()))
                        .child(div().w(px(180.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_muted).child(reason.to_string()))
                        .child(div().flex_1().min_w_0().text_color(theme.text_subtle).child(msg.to_string())),
                );
            }
            scroll = scroll.child(
                div().w_full().flex_shrink_0().flex().flex_col().gap(px(8.0))
                    .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Conditions"))
                    .child(ctable),
            );
        }

        // 4. Full Aptakube Pods table for Service & PodDisruptionBudget
        if !self.related_pods.is_empty() {
            let max_name_chars = self.related_pods.iter().map(|p| p.name.len()).max().unwrap_or(24);
            let max_node_chars = self
                .related_pods
                .iter()
                .filter_map(|p| p.raw.pointer("/spec/nodeName").and_then(|v| v.as_str()).map(|s| s.len()))
                .max()
                .unwrap_or(18);
            let name_col_w = ((max_name_chars as f32) * 7.5 + 24.0).clamp(220.0, 380.0);
            let node_col_w = ((max_node_chars as f32) * 7.5 + 24.0).clamp(180.0, 360.0);
            let pods_table_min_w = name_col_w + 64.0 + 105.0 + 155.0 + 155.0 + 72.0 + 100.0 + 160.0 + node_col_w + 115.0 + 70.0;
            page_min_w = page_min_w.max(pods_table_min_w + 32.0);

            let mut pods_table = div().flex().flex_col().w_full().min_w(px(pods_table_min_w));
            pods_table = pods_table.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(32.0))
                    .border_b_1()
                    .border_color(theme.border_default)
                    .text_size(px(13.5))
                    .text_color(theme.text_subtle)
                    .child(div().flex_1().min_w(px(name_col_w)).pr(px(8.0)).child("Name ↑"))
                    .child(div().w(px(64.0)).flex_shrink_0().pr(px(8.0)).child("Ready"))
                    .child(div().w(px(105.0)).flex_shrink_0().pr(px(8.0)).child("Status"))
                    .child(div().w(px(155.0)).flex_shrink_0().pr(px(8.0)).child("CPU Usage"))
                    .child(div().w(px(155.0)).flex_shrink_0().pr(px(8.0)).child("Memory Usage"))
                    .child(div().w(px(72.0)).flex_shrink_0().pr(px(8.0)).child("Restarts"))
                    .child(div().w(px(100.0)).flex_shrink_0().pr(px(8.0)).child("Last Restart"))
                    .child(div().w(px(160.0)).flex_shrink_0().pr(px(8.0)).child("Last Restart Reason"))
                    .child(div().w(px(node_col_w)).flex_shrink_0().pr(px(8.0)).child("Node"))
                    .child(div().w(px(115.0)).flex_shrink_0().pr(px(8.0)).child("Pod IP"))
                    .child(div().w(px(70.0)).flex_shrink_0().child("Age")),
            );
            let pod_spec = find_spec_by_kind("v1", "Pod", &[]).unwrap();
            let node_spec = find_spec_by_kind("v1", "Node", &[]).unwrap();
            for (i, pod) in self.related_pods.iter().enumerate() {
                let oa = on_action.clone();
                let (c, ns, nm, sp) = (pod.context.clone(), pod.namespace.clone(), pod.name.clone(), pod_spec.clone());
                let ready_cnt = pod.containers.iter().filter(|cd| cd.ready).count();
                let total_cnt = pod.containers.len();
                let ready_color = if total_cnt > 0 && ready_cnt == total_cnt { theme.success_text } else { theme.warning_text };
                let (_, _, status_color, _) = theme.severity_colors(pod.severity);
                let last_restart = extract_pod_last_restart(&pod.raw);
                let last_reason = extract_pod_last_restart_reason(&pod.raw);
                let pod_node = pod.raw.pointer("/spec/nodeName").and_then(|v| v.as_str()).map(String::from);
                let pod_ip = pod.raw.pointer("/status/podIP").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let pod_age = pod.created_at.map(format_age).unwrap_or_else(|| "-".to_string());
                let cpu_cell = render_pod_metric_cell(pod.cpu_usage_m.map(format_cpu_parts), pod.cpu_usage_m, pod.cpu_req_m, pod.cpu_lim_m, theme.dataviz_cpu, theme);
                let mem_cell = render_pod_metric_cell(pod.mem_usage_bytes.map(format_bytes_parts), pod.mem_usage_bytes.map(|v| v as f64), pod.mem_req_bytes.map(|v| v as f64), pod.mem_lim_bytes.map(|v| v as f64), theme.dataviz_memory, theme);
                let node_el = if let Some(ref nn) = pod_node {
                    let oa_n = on_action.clone();
                    let (cn, nname, nsp) = (pod.context.clone(), nn.clone(), node_spec.clone());
                    div()
                        .id(("rel-pod-node-lk", i))
                        .w(px(node_col_w))
                        .flex_shrink_0()
                        .pr(px(8.0))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_color(theme.brand_400)
                        .hover(|s| s.underline())
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, w, cx| {
                            oa_n(DetailAction::OpenRelated { context: cn.clone(), namespace: None, name: nname.clone(), spec: nsp.clone() }, w, cx);
                        }))
                        .child(nn.clone())
                        .into_any_element()
                } else {
                    div().w(px(node_col_w)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_subtle).child("-").into_any_element()
                };
                pods_table = pods_table.child(
                    div()
                        .id(("rel-pod", i))
                        .flex()
                        .items_center()
                        .h(px(32.0))
                        .border_b_1()
                        .border_color(theme.border_subtle)
                        .hover(|s| s.bg(theme.bg_hover))
                        .text_size(px(12.5))
                        .child(
                            div()
                                .id(("rel-pod-lk", i))
                                .flex_1()
                                .min_w(px(name_col_w))
                                .pr(px(8.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_color(theme.brand_400)
                                .hover(|s| s.underline())
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    oa(DetailAction::OpenRelated { context: c.clone(), namespace: ns.clone(), name: nm.clone(), spec: sp.clone() }, window, cx);
                                }))
                                .child(pod.name.clone()),
                        )
                        .child(div().w(px(64.0)).flex_shrink_0().pr(px(8.0)).text_color(ready_color).child(format!("{ready_cnt}/{total_cnt}")))
                        .child(div().w(px(105.0)).flex_shrink_0().pr(px(8.0)).overflow_hidden().text_ellipsis().text_color(status_color).child(pod.status_text.clone()))
                        .child(div().w(px(155.0)).flex_shrink_0().pr(px(10.0)).child(cpu_cell))
                        .child(div().w(px(155.0)).flex_shrink_0().pr(px(10.0)).child(mem_cell))
                        .child(div().w(px(72.0)).flex_shrink_0().pr(px(8.0)).text_color(if pod.restarts > 0 { theme.text_default } else { theme.text_subtle }).child(pod.restarts.to_string()))
                        .child(div().w(px(100.0)).flex_shrink_0().pr(px(8.0)).text_color(if last_restart.is_some() { theme.warning_text } else { theme.text_subtle }).child(last_restart.unwrap_or_else(|| "-".to_string())))
                        .child(div().w(px(160.0)).flex_shrink_0().pr(px(8.0)).overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(theme.text_muted).child(last_reason.unwrap_or_else(|| "-".to_string())))
                        .child(node_el)
                        .child(div().w(px(115.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_muted).child(pod_ip))
                        .child(div().w(px(70.0)).flex_shrink_0().text_color(theme.text_subtle).child(pod_age)),
                );
            }
            let heading = if self.spec.kind == "PodDisruptionBudget" { "Matching Pods" } else { "Pods" };
            scroll = scroll.child(
                div()
                    .w_full()
                    .min_w(px(pods_table_min_w))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div().flex().items_center().gap(px(8.0))
                            .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(heading))
                            .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child(format!("({})", self.related_pods.len()))),
                    )
                    .child(pods_table),
            );
        }

        self.wrap_page_scroll(false, page_min_w, scroll, theme, cx).into_any_element()
    }

    /// Wrap a whole-page 2D scroll view (`overflow_scroll`, matching Aptakube's `rJ = <div class="h-full overflow-auto">`)
    /// with Shift+Wheel horizontal support and a subtle pinned horizontal scrollbar when content exceeds viewport width.
    fn wrap_page_scroll(
        &self,
        is_revisions: bool,
        page_min_w: f32,
        scroll: gpui::Stateful<gpui::Div>,
        theme: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let handle = if is_revisions {
            self.revisions_scroll.clone()
        } else {
            self.overview_scroll.clone()
        };
        let bounds = handle.bounds();
        let view_w = f32::from(bounds.size.width);
        let max_x = f32::from(handle.max_offset().x);
        let cur_x = (-f32::from(handle.offset().x)).clamp(0.0, max_x.max(0.0));
        let show_bar = max_x > 1.0 || (view_w <= 0.0 && page_min_w > 1000.0);
        let eff_view_w = if view_w > 0.0 { view_w } else { 1040.0 };
        let eff_max_x = if view_w > 0.0 { max_x } else { (page_min_w - 1040.0).max(1.0) };
        let total_w = (eff_view_w + eff_max_x).max(1.0);
        let thumb_frac = (eff_view_w / total_w).clamp(0.12, 1.0);
        let left_frac = if eff_max_x > 0.0 {
            (cur_x / eff_max_x).clamp(0.0, 1.0) * (1.0 - thumb_frac)
        } else {
            0.0
        };

        let h_wheel = handle.clone();
        let scroll_el = scroll
            .flex_1()
            .min_h_0()
            .w_full()
            .max_w_full()
            .min_w_0()
            .overflow_scroll()
            .track_scroll(&handle)
            .on_scroll(cx.listener(move |_, ev: &gpui::ScrollEvent, window, cx| {
                // Fallback for mice/drivers that keep Shift+Wheel on delta.y instead of swapping to delta.x
                if ev.modifiers.shift {
                    let delta = ev.delta.pixel_delta(window.line_height());
                    if delta.x == px(0.0) && delta.y != px(0.0) {
                        let max_ox = f32::from(h_wheel.max_offset().x);
                        if max_ox > 0.5 {
                            let off = h_wheel.offset();
                            let next_x = (f32::from(off.x) + f32::from(delta.y)).clamp(-max_ox, 0.0);
                            h_wheel.set_offset(point(px(next_x), off.y));
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                }
            }));

        let mut outer = div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(scroll_el);

        if show_bar {
            let h_bar = handle.clone();
            let bar_id = if is_revisions { "det-rev-hbar" } else { "det-ov-hbar" };
            let is_dragging = self
                .hscroll_drag
                .map(|d| d.is_revisions == is_revisions)
                .unwrap_or(false);
            outer = outer.child(
                div()
                    .id(bar_id)
                    .w_full()
                    .h(px(12.0))
                    .px(px(10.0))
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
                        let off = h_bar.offset();
                        let cur = (-f32::from(off.x)).clamp(0.0, mx);
                        let tf = (tw / (tw + mx)).clamp(0.12, 1.0);
                        let lf = (cur / mx) * (1.0 - tf);
                        let target_scroll_x = if rel >= lf && rel <= lf + tf {
                            cur
                        } else {
                            let centered = ((rel - tf * 0.5) / (1.0 - tf).max(0.001)).clamp(0.0, 1.0);
                            let nx = centered * mx;
                            h_bar.set_offset(point(px(-nx), off.y));
                            nx
                        };
                        this.hscroll_drag = Some(HScrollDrag {
                            start_x: click_x,
                            start_scroll_x: target_scroll_x,
                            max_x: mx,
                            track_w: tw,
                            is_revisions,
                        });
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
                                    .left(gpui::relative(left_frac))
                                    .w(gpui::relative(thumb_frac))
                                    .rounded_full()
                                    .bg(if is_dragging {
                                        theme.icon_default
                                    } else {
                                        theme.border_strong
                                    }),
                            ),
                    ),
            );
        }

        outer
    }

    /// Aptakube-exact Multi-Pod Workload Overview layout
    /// (Deployment, StatefulSet, DaemonSet, ReplicaSet, Job, CronJob):
    /// 1) Collapsible 3-column Owner & References | Labels | Annotations box
    /// 2) Borderless Workload Metadata row (Strategy / Schedule / Config + Conditions)
    /// 3) Scheduling section (Node Selector, Topology Spread Constraints, Tolerations)
    /// 4) Containers section (live aggregated CPU & Memory Usage + Allocation cards)
    /// 5) Pods section (status dot + desired/updated/ready/available summary + full table with Node link)
    ///    or Jobs section for CronJob
    fn render_workload_overview(
        &mut self,
        item: &ResourceItem,
        raw: &Value,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut scroll = div()
            .id("det-overview-scroll")
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(22.0));

        // Resolve pod template spec pointer (/spec/jobTemplate/spec/template/spec for CronJob)
        let pod_spec_opt = if self.spec.kind == "CronJob" {
            raw.pointer("/spec/jobTemplate/spec/template/spec")
        } else {
            raw.pointer("/spec/template/spec")
        };

        // 1. Collect References from pod template spec
        let sa_name = pod_spec_opt
            .and_then(|ps| ps.get("serviceAccountName").or_else(|| ps.get("serviceAccount")))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from);
        let priority_class = pod_spec_opt
            .and_then(|ps| ps.get("priorityClassName"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from);

        let mut ref_configmaps = BTreeSet::new();
        let mut ref_secrets = BTreeSet::new();
        let mut ref_pvcs = BTreeSet::new();
        if let Some(ps) = pod_spec_opt {
            if let Some(vols) = ps.get("volumes").and_then(|v| v.as_array()) {
                for v in vols {
                    if let Some(n) = v.pointer("/configMap/name").and_then(|x| x.as_str()) {
                        ref_configmaps.insert(n.to_string());
                    }
                    if let Some(n) = v.pointer("/secret/secretName").and_then(|x| x.as_str()) {
                        ref_secrets.insert(n.to_string());
                    }
                    if let Some(n) = v.pointer("/persistentVolumeClaim/claimName").and_then(|x| x.as_str()) {
                        ref_pvcs.insert(n.to_string());
                    }
                    if let Some(sources) = v.pointer("/projected/sources").and_then(|x| x.as_array()) {
                        for src in sources {
                            if let Some(n) = src.pointer("/configMap/name").and_then(|x| x.as_str()) {
                                ref_configmaps.insert(n.to_string());
                            }
                            if let Some(n) = src.pointer("/secret/name").and_then(|x| x.as_str()) {
                                ref_secrets.insert(n.to_string());
                            }
                        }
                    }
                }
            }
            for key in ["containers", "initContainers"] {
                if let Some(cs) = ps.get(key).and_then(|v| v.as_array()) {
                    for c in cs {
                        if let Some(efs) = c.get("envFrom").and_then(|v| v.as_array()) {
                            for ef in efs {
                                if let Some(n) = ef.pointer("/configMapRef/name").and_then(|x| x.as_str()) {
                                    ref_configmaps.insert(n.to_string());
                                }
                                if let Some(n) = ef.pointer("/secretRef/name").and_then(|x| x.as_str()) {
                                    ref_secrets.insert(n.to_string());
                                }
                            }
                        }
                        if let Some(envs) = c.get("env").and_then(|v| v.as_array()) {
                            for e in envs {
                                if let Some(n) = e.pointer("/valueFrom/configMapKeyRef/name").and_then(|x| x.as_str()) {
                                    ref_configmaps.insert(n.to_string());
                                }
                                if let Some(n) = e.pointer("/valueFrom/secretKeyRef/name").and_then(|x| x.as_str()) {
                                    ref_secrets.insert(n.to_string());
                                }
                            }
                        }
                    }
                }
            }
            if let Some(ips) = ps.get("imagePullSecrets").and_then(|v| v.as_array()) {
                for s in ips {
                    if let Some(n) = s.get("name").and_then(|x| x.as_str()) {
                        ref_secrets.insert(n.to_string());
                    }
                }
            }
        }

        // Collapsible 3-column Owner & References | Labels | Annotations box
        let labels_vec: Vec<(String, String)> = item.labels.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let annos_vec: Vec<(String, String)> = item.annotations.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let l_limit = if self.show_all_labels { labels_vec.len() } else { 3.min(labels_vec.len()) };
        let a_limit = if self.show_all_annotations { annos_vec.len() } else { 3.min(annos_vec.len()) };
        let l_extra = labels_vec.len().saturating_sub(l_limit);
        let a_extra = annos_vec.len().saturating_sub(a_limit);
        let has_refs = !item.owner_refs.is_empty()
            || sa_name.is_some()
            || priority_class.is_some()
            || !ref_configmaps.is_empty()
            || !ref_secrets.is_empty()
            || !ref_pvcs.is_empty();

        let top_meta_box = div()
            .w_full()
            .flex_shrink_0()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border_default)
            .bg(theme.bg_default)
            .p(px(10.0))
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(
                div()
                    .id("wl-meta-collapse")
                    .size(px(20.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(theme.bg_hover))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .flex_shrink_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.labels_collapsed = !this.labels_collapsed;
                        cx.notify();
                    }))
                    .child(icon_svg(
                        if self.labels_collapsed { "icons/chevron-right.svg" } else { "icons/chevron-down.svg" },
                        12.0,
                        theme.icon_muted,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .when(self.labels_collapsed, |el| {
                        el.items_center()
                            .gap(px(14.0))
                            .text_size(px(12.0))
                            .text_color(theme.text_subtle)
                            .child(if item.owner_refs.is_empty() { "References" } else { "Owner & References" })
                            .child(format!("Labels ({})", labels_vec.len()))
                            .child(format!("Annotations ({})", annos_vec.len()))
                    })
                    .when(!self.labels_collapsed, |el| {
                        let mut row = el;
                        if has_refs {
                            let mut ref_col = div()
                                .w(px(210.0))
                                .flex_shrink_0()
                                .pr(px(12.0))
                                .border_r_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(8.0));

                            if !item.owner_refs.is_empty() {
                                let mut owner_sec = div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Owner"));
                                for (oi, oref) in item.owner_refs.iter().enumerate() {
                                    let label = format!("{}: {}", oref.kind, oref.name);
                                    if let Some(sp) = find_spec_by_kind(&oref.api_version, &oref.kind, &[]) {
                                        let oa = on_action.clone();
                                        let (ctx, ns, nm) = (self.context.clone(), self.namespace.clone(), oref.name.clone());
                                        owner_sec = owner_sec.child(
                                            div()
                                                .id(("wl-owner-lk", oi))
                                                .text_size(px(12.0))
                                                .text_color(theme.brand_400)
                                                .hover(|s| s.underline())
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .whitespace_nowrap()
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |_, _, w, cx| {
                                                    oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: ns.clone(), name: nm.clone(), spec: sp.clone() }, w, cx);
                                                }))
                                                .child(label),
                                        );
                                    } else {
                                        owner_sec = owner_sec.child(div().text_size(px(12.0)).text_color(theme.text_default).child(label));
                                    }
                                }
                                ref_col = ref_col.child(owner_sec);
                            }

                            let mut refs_sec = div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("References"));
                            let mut any_ref = false;

                            if let Some(ref sa) = sa_name {
                                any_ref = true;
                                refs_sec = refs_sec.child(render_ref_group(
                                    "ServiceAccount",
                                    "v1",
                                    "ServiceAccount",
                                    &[sa.clone()],
                                    true,
                                    &self.context,
                                    self.namespace.as_deref(),
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                            if let Some(ref pc) = priority_class {
                                any_ref = true;
                                refs_sec = refs_sec.child(render_ref_group(
                                    "PriorityClass",
                                    "scheduling.k8s.io/v1",
                                    "PriorityClass",
                                    &[pc.clone()],
                                    false,
                                    &self.context,
                                    None,
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                            if !ref_configmaps.is_empty() {
                                any_ref = true;
                                let list: Vec<String> = ref_configmaps.iter().cloned().collect();
                                refs_sec = refs_sec.child(render_ref_group(
                                    "ConfigMaps",
                                    "v1",
                                    "ConfigMap",
                                    &list,
                                    true,
                                    &self.context,
                                    self.namespace.as_deref(),
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                            if !ref_secrets.is_empty() {
                                any_ref = true;
                                let list: Vec<String> = ref_secrets.iter().cloned().collect();
                                refs_sec = refs_sec.child(render_ref_group(
                                    "Secrets",
                                    "v1",
                                    "Secret",
                                    &list,
                                    true,
                                    &self.context,
                                    self.namespace.as_deref(),
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                            if !ref_pvcs.is_empty() {
                                any_ref = true;
                                let list: Vec<String> = ref_pvcs.iter().cloned().collect();
                                refs_sec = refs_sec.child(render_ref_group(
                                    "PersistentVolumeClaims",
                                    "v1",
                                    "PersistentVolumeClaim",
                                    &list,
                                    true,
                                    &self.context,
                                    self.namespace.as_deref(),
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                            if any_ref {
                                ref_col = ref_col.child(refs_sec);
                            }
                            row = row.child(ref_col);
                        }

                        // Labels column
                        let mut l_col = div()
                            .flex_1()
                            .min_w_0()
                            .px(px(12.0))
                            .border_r_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).pb(px(2.0)).child("Labels"));
                        if labels_vec.is_empty() {
                            l_col = l_col.child(div().text_size(px(12.0)).text_color(theme.text_placeholder).child("-"));
                        } else {
                            for (k, v) in labels_vec.iter().take(l_limit) {
                                l_col = l_col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(12.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(div().text_color(theme.text_default).child(format!("{k}:")))
                                        .child(div().text_color(theme.text_subtle).overflow_hidden().text_ellipsis().child(v.clone())),
                                );
                            }
                            if l_extra > 0 || (self.show_all_labels && labels_vec.len() > 3) {
                                l_col = l_col.child(
                                    div()
                                        .id("wl-labels-more")
                                        .pt(px(2.0))
                                        .text_size(px(11.5))
                                        .text_color(theme.text_subtle)
                                        .hover(|s| s.text_color(theme.text_default))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_all_labels = !this.show_all_labels;
                                            cx.notify();
                                        }))
                                        .child(if self.show_all_labels { "Show less".to_string() } else { format!("+{l_extra} more") }),
                                );
                            }
                        }

                        // Annotations column
                        let mut a_col = div()
                            .flex_grow(1.4)
                            .flex_basis(px(0.0))
                            .min_w_0()
                            .pl(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).pb(px(2.0)).child("Annotations"));
                        if annos_vec.is_empty() {
                            a_col = a_col.child(div().text_size(px(12.0)).text_color(theme.text_placeholder).child("-"));
                        } else {
                            for (k, v) in annos_vec.iter().take(a_limit) {
                                a_col = a_col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(12.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(div().text_color(theme.text_default).child(format!("{k}:")))
                                        .child(div().text_color(theme.text_subtle).overflow_hidden().text_ellipsis().child(v.clone())),
                                );
                            }
                            if a_extra > 0 || (self.show_all_annotations && annos_vec.len() > 3) {
                                a_col = a_col.child(
                                    div()
                                        .id("wl-annos-more")
                                        .pt(px(2.0))
                                        .text_size(px(11.5))
                                        .text_color(theme.text_subtle)
                                        .hover(|s| s.text_color(theme.text_default))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_all_annotations = !this.show_all_annotations;
                                            cx.notify();
                                        }))
                                        .child(if self.show_all_annotations { "Show less".to_string() } else { format!("+{a_extra} more") }),
                                );
                            }
                        }

                        row.child(l_col).child(a_col)
                    }),
            );
        scroll = scroll.child(top_meta_box);

        // 2. Borderless Workload Metadata Row (Strategy/Config + Conditions)
        let conds_list: Vec<(String, bool)> = raw
            .pointer("/status/conditions")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| {
                        let ct = c.get("type")?.as_str()?;
                        let st = c.get("status")?.as_str()?;
                        Some((ct.to_string(), st == "True"))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let render_conditions_col = |conds: Vec<(String, bool)>| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Conditions"))
                .child(if conds.is_empty() {
                    div().text_size(px(13.0)).text_color(theme.text_subtle).child("-").into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(10.0))
                        .children(conds.into_iter().map(|(ct, is_true)| {
                            div()
                                .text_size(px(13.0))
                                .text_color(if is_true { theme.text_default } else { theme.warning_text })
                                .child(ct)
                        }))
                        .into_any_element()
                })
        };

        let meta_row = match self.spec.kind.as_str() {
            "Deployment" => {
                let strat_type = raw
                    .pointer("/spec/strategy/type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("RollingUpdate")
                    .to_string();
                let strat_sub = if strat_type == "RollingUpdate" {
                    let surge = raw
                        .pointer("/spec/strategy/rollingUpdate/maxSurge")
                        .map(json_scalar_to_string)
                        .unwrap_or_else(|| "25%".to_string());
                    let unavail = raw
                        .pointer("/spec/strategy/rollingUpdate/maxUnavailable")
                        .map(json_scalar_to_string)
                        .unwrap_or_else(|| "25%".to_string());
                    Some(format!("surge: {surge}, unavailable: {unavail}"))
                } else {
                    None
                };
                div()
                    .flex()
                    .items_start()
                    .gap(px(24.0))
                    .px(px(2.0))
                    .child(
                        div()
                            .w(px(230.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Deployment Strategy"))
                            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(strat_type))
                            .when_some(strat_sub, |el, s| {
                                el.child(div().text_size(px(12.0)).text_color(theme.text_subtle).child(s))
                            }),
                    )
                    .child(render_conditions_col(conds_list))
            }
            "StatefulSet" => {
                let strat_type = raw
                    .pointer("/spec/updateStrategy/type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("RollingUpdate")
                    .to_string();
                let partition = raw
                    .pointer("/spec/updateStrategy/rollingUpdate/partition")
                    .and_then(|v| v.as_i64())
                    .map(|p| format!("partition: {p}"));
                let pod_mgmt = raw
                    .pointer("/spec/podManagementPolicy")
                    .and_then(|v| v.as_str())
                    .unwrap_or("OrderedReady")
                    .to_string();
                let svc_name = raw
                    .pointer("/spec/serviceName")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);

                let svc_cell = if let Some(ref sn) = svc_name {
                    let oa = on_action.clone();
                    let (ctx, ns, nm) = (self.context.clone(), self.namespace.clone(), sn.clone());
                    let sp = find_spec_by_kind("v1", "Service", &[]).unwrap();
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Service Name"))
                        .child(
                            div()
                                .id("sts-svc-link")
                                .text_size(px(13.0))
                                .text_color(theme.brand_400)
                                .hover(|s| s.underline())
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, w, cx| {
                                    oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: ns.clone(), name: nm.clone(), spec: sp.clone() }, w, cx);
                                }))
                                .child(sn.clone()),
                        )
                } else {
                    node_grid_field("Service Name", "-".to_string(), theme)
                };

                div()
                    .flex()
                    .items_start()
                    .gap(px(20.0))
                    .px(px(2.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Update Strategy"))
                            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(strat_type))
                            .when_some(partition, |el, s| el.child(div().text_size(px(12.0)).text_color(theme.text_subtle).child(s))),
                    )
                    .child(node_grid_field("Pod Management", pod_mgmt, theme))
                    .child(svc_cell)
                    .child(render_conditions_col(conds_list))
            }
            "DaemonSet" => {
                let strat_type = raw
                    .pointer("/spec/updateStrategy/type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("RollingUpdate")
                    .to_string();
                let strat_sub = if strat_type == "RollingUpdate" {
                    let unavail = raw
                        .pointer("/spec/updateStrategy/rollingUpdate/maxUnavailable")
                        .map(json_scalar_to_string)
                        .unwrap_or_else(|| "1".to_string());
                    let surge = raw
                        .pointer("/spec/updateStrategy/rollingUpdate/maxSurge")
                        .map(json_scalar_to_string);
                    Some(match surge {
                        Some(sg) => format!("surge: {sg}, unavailable: {unavail}"),
                        None => format!("maxUnavailable: {unavail}"),
                    })
                } else {
                    None
                };
                div()
                    .flex()
                    .items_start()
                    .gap(px(24.0))
                    .px(px(2.0))
                    .child(
                        div()
                            .w(px(230.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Update Strategy"))
                            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(strat_type))
                            .when_some(strat_sub, |el, s| el.child(div().text_size(px(12.0)).text_color(theme.text_subtle).child(s))),
                    )
                    .child(render_conditions_col(conds_list))
            }
            "Job" => {
                let start_dt = raw
                    .pointer("/status/startTime")
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| dt.with_timezone(&Utc));
                let comp_dt = raw
                    .pointer("/status/completionTime")
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| dt.with_timezone(&Utc));
                let start_str = start_dt.map(format_age).unwrap_or_else(|| "-".to_string());
                let comp_str = comp_dt.map(format_age).unwrap_or_else(|| "-".to_string());
                let dur_str = match (start_dt, comp_dt) {
                    (Some(s), Some(e)) => format_duration_secs((e - s).num_seconds().max(0)),
                    (Some(s), None) => format_duration_secs((Utc::now() - s).num_seconds().max(0)),
                    _ => "-".to_string(),
                };
                let (_, _, st_color, _) = theme.severity_colors(item.severity);
                let completions = raw.pointer("/spec/completions").and_then(|v| v.as_i64()).unwrap_or(1);
                let succeeded = raw.pointer("/status/succeeded").and_then(|v| v.as_i64()).unwrap_or(0);
                let failures = raw.pointer("/status/failed").and_then(|v| v.as_i64()).unwrap_or(0);
                let parallelism = raw.pointer("/spec/parallelism").and_then(|v| v.as_i64()).unwrap_or(1).to_string();
                let backoff = raw.pointer("/spec/backoffLimit").and_then(|v| v.as_i64()).unwrap_or(6).to_string();
                let mode = raw.pointer("/spec/completionMode").and_then(|v| v.as_str()).unwrap_or("NonIndexed").to_string();
                let suspend = raw.pointer("/spec/suspend").and_then(|v| v.as_bool()).unwrap_or(false);

                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .px(px(2.0))
                    .child(
                        div().flex().items_start().gap(px(16.0))
                            .child(node_grid_field("Start Time", start_str, theme))
                            .child(node_grid_field("Completion Time", comp_str, theme))
                            .child(node_grid_field("Duration", dur_str, theme))
                            .child(
                                div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Status"))
                                    .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(st_color).child(item.status_text.clone())),
                            ),
                    )
                    .child(
                        div().flex().items_start().gap(px(16.0))
                            .child(node_grid_field("Parallelism", parallelism, theme))
                            .child(node_grid_field("Backoff Limit", backoff, theme))
                            .child(node_grid_field("Completion Mode", mode, theme))
                            .child(node_grid_field("Suspend", if suspend { "Yes".into() } else { "No".into() }, theme)),
                    )
                    .child(
                        div().flex().items_start().gap(px(16.0))
                            .child(node_grid_field("Completions", format!("{succeeded}/{completions}"), theme))
                            .child(node_grid_field("Failures", failures.to_string(), theme))
                            .child(render_conditions_col(conds_list)),
                    )
            }
            "CronJob" => {
                let schedule = raw.pointer("/spec/schedule").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let tz = raw.pointer("/spec/timeZone").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("-").to_string();
                let suspend = raw.pointer("/spec/suspend").and_then(|v| v.as_bool()).unwrap_or(false);
                let concurrency = raw.pointer("/spec/concurrencyPolicy").and_then(|v| v.as_str()).unwrap_or("Allow").to_string();
                let last_sched = raw
                    .pointer("/status/lastScheduleTime")
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| format_age(dt.with_timezone(&Utc)))
                    .unwrap_or_else(|| "-".to_string());
                let last_ok = raw
                    .pointer("/status/lastSuccessfulTime")
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| format_age(dt.with_timezone(&Utc)))
                    .unwrap_or_else(|| "-".to_string());
                let hist_ok = raw.pointer("/spec/successfulJobsHistoryLimit").and_then(|v| v.as_i64()).unwrap_or(3).to_string();
                let hist_fail = raw.pointer("/spec/failedJobsHistoryLimit").and_then(|v| v.as_i64()).unwrap_or(1).to_string();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .px(px(2.0))
                    .child(
                        div().flex().items_start().gap(px(16.0))
                            .child(
                                div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Schedule"))
                                    .child(div().text_size(px(13.0)).font_family(crate::theme::MONO_FONT).text_color(theme.text_default).child(schedule)),
                            )
                            .child(node_grid_field("Timezone", tz, theme))
                            .child(node_grid_field("Last Schedule", last_sched, theme))
                            .child(node_grid_field("Last Successful", last_ok, theme)),
                    )
                    .child(
                        div().flex().items_start().gap(px(16.0))
                            .child(
                                div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Suspended"))
                                    .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(if suspend { theme.warning_text } else { theme.success_text }).child(if suspend { "Yes" } else { "No" })),
                            )
                            .child(node_grid_field("Concurrency Policy", concurrency, theme))
                            .child(node_grid_field("Successful Jobs History Limit", hist_ok, theme))
                            .child(node_grid_field("Failed Jobs History Limit", hist_fail, theme)),
                    )
            }
            _ => {
                // ReplicaSet
                let sel_str = raw
                    .pointer("/spec/selector/matchLabels")
                    .and_then(|v| v.as_object())
                    .map(|m| m.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect::<Vec<_>>().join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                div()
                    .flex()
                    .items_start()
                    .gap(px(24.0))
                    .px(px(2.0))
                    .child(node_grid_field("Selector", sel_str, theme))
                    .child(render_conditions_col(conds_list))
            }
        };
        scroll = scroll.child(meta_row.w_full().flex_shrink_0());

        // 3. Scheduling Section (from pod template spec)
        if let Some(ps) = pod_spec_opt {
            let node_sel = ps.get("nodeSelector").and_then(|v| v.as_object());
            let topo_spread = ps.get("topologySpreadConstraints").and_then(|v| v.as_array());
            let tolerations = ps.get("tolerations").and_then(|v| v.as_array());
            let has_sched = node_sel.map(|m| !m.is_empty()).unwrap_or(false)
                || topo_spread.map(|a| !a.is_empty()).unwrap_or(false)
                || tolerations.map(|a| !a.is_empty()).unwrap_or(false);

            if has_sched {
                let mut sched = div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .px(px(2.0))
                    .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Scheduling"));

                if let Some(ns_map) = node_sel.filter(|m| !m.is_empty()) {
                    let mut col = div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Node Selector"));
                    for (k, v) in ns_map {
                        col = col.child(
                            div()
                                .flex()
                                .gap(px(4.0))
                                .text_size(px(12.5))
                                .child(div().text_color(theme.text_default).child(format!("{k}:")))
                                .child(div().text_color(theme.text_subtle).child(v.as_str().unwrap_or("").to_string())),
                        );
                    }
                    sched = sched.child(col);
                }

                if let Some(arr) = topo_spread.filter(|a| !a.is_empty()) {
                    let mut col = div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Topology Spread Constraints"));
                    for item_tc in arr {
                        let tk = item_tc.get("topologyKey").and_then(|v| v.as_str()).unwrap_or("-");
                        let skew = item_tc.get("maxSkew").and_then(|v| v.as_i64()).unwrap_or(1);
                        let when_u = item_tc.get("whenUnsatisfiable").and_then(|v| v.as_str()).unwrap_or("-");
                        let sel_labels = item_tc.pointer("/labelSelector/matchLabels").and_then(|v| v.as_object());
                        let mut box_c = div()
                            .w(px(340.0))
                            .p(px(12.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(theme.border_default)
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(12.5)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_strong).child(tk.to_string()))
                            .child(
                                div().flex().gap(px(4.0)).text_size(px(12.0))
                                    .child(div().text_color(theme.text_subtle).child("maxSkew:"))
                                    .child(div().text_color(theme.text_default).child(skew.to_string())),
                            )
                            .child(
                                div().flex().gap(px(4.0)).text_size(px(12.0))
                                    .child(div().text_color(theme.text_subtle).child("whenUnsatisfiable:"))
                                    .child(div().text_color(theme.text_default).child(when_u.to_string())),
                            );
                        if let Some(ml) = sel_labels.filter(|m| !m.is_empty()) {
                            box_c = box_c.child(div().pt(px(4.0)).text_size(px(11.5)).text_color(theme.text_subtle).child("Selector Labels"));
                            for (lk, lv) in ml {
                                box_c = box_c.child(
                                    div().flex().gap(px(4.0)).text_size(px(12.0))
                                        .child(div().text_color(theme.text_default).child(format!("{lk}:")))
                                        .child(div().text_color(theme.text_subtle).child(lv.as_str().unwrap_or("").to_string())),
                                );
                            }
                        }
                        col = col.child(box_c);
                    }
                    sched = sched.child(col);
                }

                if let Some(tols) = tolerations.filter(|a| !a.is_empty()) {
                    let mut col = div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Tolerations"));
                    for t in tols {
                        let k = t.get("key").and_then(|v| v.as_str()).unwrap_or("*");
                        let op = t.get("operator").and_then(|v| v.as_str()).unwrap_or("Equal");
                        let val = t.get("value").and_then(|v| v.as_str()).unwrap_or("");
                        let eff = t.get("effect").and_then(|v| v.as_str()).unwrap_or("");
                        let secs = t.get("tolerationSeconds").and_then(|v| v.as_i64());
                        let mut text = if op == "Exists" {
                            format!("{k}: Exists")
                        } else if !val.is_empty() {
                            format!("{k}={val}")
                        } else {
                            k.to_string()
                        };
                        if !eff.is_empty() {
                            text.push_str(&format!(" ({eff})"));
                        }
                        if let Some(s) = secs {
                            text.push_str(&format!(" for {s}s"));
                        }
                        col = col.child(div().text_size(px(12.5)).text_color(theme.text_default).child(text));
                    }
                    sched = sched.child(col);
                }

                scroll = scroll.child(sched.w_full().flex_shrink_0());
            }
        }

        // 4. Containers Section (from pod template spec, with live aggregated CPU & Memory Usage)
        if let Some(ps) = pod_spec_opt {
            let running_pod_count = self
                .related_pods
                .iter()
                .filter(|p| p.raw.pointer("/status/phase").and_then(|v| v.as_str()) == Some("Running"))
                .count()
                .max(1) as f64;

            for (section_label, spec_key) in [("Init Containers", "initContainers"), ("Containers", "containers")] {
                let Some(cs) = ps.get(spec_key).and_then(|v| v.as_array()).filter(|a| !a.is_empty()) else {
                    continue;
                };
                let mut cards_row = div().flex().flex_wrap().gap(px(14.0));
                for c in cs {
                    let cname = c.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let image = c.get("image").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                    let cpu_req_per = c.pointer("/resources/requests/cpu").and_then(|v| v.as_str()).and_then(parse_cpu_millicores);
                    let cpu_lim_per = c.pointer("/resources/limits/cpu").and_then(|v| v.as_str()).and_then(parse_cpu_millicores);
                    let mem_req_per = c.pointer("/resources/requests/memory").and_then(|v| v.as_str()).and_then(parse_memory_bytes);
                    let mem_lim_per = c.pointer("/resources/limits/memory").and_then(|v| v.as_str()).and_then(parse_memory_bytes);

                    let live = self.container_metrics.get(&cname).copied();
                    let live_cpu = live.map(|(cpu, _)| cpu);
                    let live_mem = live.map(|(_, mem)| mem);

                    // Scale bar reference by running pod count when live metrics are aggregated across >1 pods
                    let scale = if live.is_some() { running_pod_count } else { 1.0 };
                    let cpu_req_bar = cpu_req_per.map(|v| v * scale);
                    let cpu_lim_bar = cpu_lim_per.map(|v| v * scale);
                    let mem_req_bar = mem_req_per.map(|v| (v as f64) * scale);
                    let mem_lim_bar = mem_lim_per.map(|v| (v as f64) * scale);

                    let card = div()
                        .min_w(px(330.0))
                        .max_w(px(460.0))
                        .flex_1()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(theme.border_default)
                        .bg(theme.bg_default)
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        // Header: box icon + container name + image
                        .child(
                            div()
                                .px(px(14.0))
                                .py(px(12.0))
                                .border_b_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(icon_svg("icons/layers.svg", 13.5, theme.icon_muted))
                                        .child(div().text_size(px(13.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(cname.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_subtle)
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(image),
                                ),
                        )
                        // Body: 2-column CPU Usage & Memory Usage + Allocation
                        .child(
                            div()
                                .px(px(14.0))
                                .py(px(12.0))
                                .flex()
                                .gap(px(18.0))
                                .child(render_container_usage_col(
                                    "CPU Usage",
                                    "icons/cpu.svg",
                                    live_cpu.map(format_cpu_parts),
                                    live_cpu,
                                    cpu_req_bar,
                                    cpu_lim_bar,
                                    cpu_req_per.map(format_cpu),
                                    cpu_lim_per.map(format_cpu),
                                    theme.dataviz_cpu,
                                    theme,
                                ))
                                .child(render_container_usage_col(
                                    "Memory Usage",
                                    "icons/hard-drive.svg",
                                    live_mem.map(format_bytes_parts),
                                    live_mem.map(|v| v as f64),
                                    mem_req_bar,
                                    mem_lim_bar,
                                    mem_req_per.map(format_bytes),
                                    mem_lim_per.map(format_bytes),
                                    theme.dataviz_memory,
                                    theme,
                                )),
                        );

                    cards_row = cards_row.child(card);
                }

                scroll = scroll.child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(section_label))
                        .child(cards_row),
                );
            }
        }

        // 5. Pods Section (or Jobs Section for CronJob) — overflow-visible directly inside whole-page scroll (matching Aptakube!)
        let page_min_w: f32;
        if self.spec.kind == "CronJob" {
            let active_cnt = raw
                .pointer("/status/active")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            let total_jobs = self.revisions.len();
            let job_spec = find_spec_by_kind("batch/v1", "Job", &[]).unwrap();
            let jobs_min_w = 720.0_f32;
            page_min_w = jobs_min_w + 32.0;

            let mut jobs_table = div().flex().flex_col().w_full().min_w(px(jobs_min_w));
            jobs_table = jobs_table.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(32.0))
                    .border_b_1()
                    .border_color(theme.border_default)
                    .text_size(px(12.0))
                    .text_color(theme.text_subtle)
                    .child(div().flex_1().min_w(px(200.0)).pr(px(8.0)).child("Name"))
                    .child(div().w(px(110.0)).flex_shrink_0().pr(px(8.0)).child("Completions"))
                    .child(div().w(px(110.0)).flex_shrink_0().pr(px(8.0)).child("Status"))
                    .child(div().w(px(90.0)).flex_shrink_0().child("Age")),
            );
            if self.revisions.is_empty() {
                jobs_table = jobs_table.child(
                    div()
                        .py(px(18.0))
                        .text_size(px(12.0))
                        .text_color(theme.text_subtle)
                        .child("No jobs created by this CronJob yet."),
                );
            } else {
                for (i, job) in self.revisions.iter().enumerate() {
                    let oa = on_action.clone();
                    let (c, ns, nm, sp) = (job.context.clone(), job.namespace.clone(), job.name.clone(), job_spec.clone());
                    let succ = job.raw.pointer("/status/succeeded").and_then(|v| v.as_i64()).unwrap_or(0);
                    let comp = job.raw.pointer("/spec/completions").and_then(|v| v.as_i64()).unwrap_or(1);
                    let (_, _, status_color, _) = theme.severity_colors(job.severity);
                    let age = job.created_at.map(format_age).unwrap_or_else(|| "-".to_string());
                    jobs_table = jobs_table.child(
                        div()
                            .id(("cj-job-row", i))
                            .flex()
                            .items_center()
                            .h(px(32.0))
                            .border_b_1()
                            .border_color(theme.border_subtle)
                            .hover(|s| s.bg(theme.bg_hover))
                            .text_size(px(12.5))
                            .child(
                                div()
                                    .id(("cj-job-link", i))
                                    .flex_1()
                                    .min_w(px(200.0))
                                    .pr(px(8.0))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_color(theme.brand_400)
                                    .hover(|s| s.underline())
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |_, _, w, cx| {
                                        oa(DetailAction::OpenRelated { context: c.clone(), namespace: ns.clone(), name: nm.clone(), spec: sp.clone() }, w, cx);
                                    }))
                                    .child(job.name.clone()),
                            )
                            .child(div().w(px(110.0)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_default).child(format!("{succ}/{comp}")))
                            .child(div().w(px(110.0)).flex_shrink_0().pr(px(8.0)).text_color(status_color).child(job.status_text.clone()))
                            .child(div().w(px(90.0)).flex_shrink_0().text_color(theme.text_subtle).child(age)),
                    );
                }
            }

            scroll = scroll.child(
                div()
                    .w_full()
                    .min_w(px(jobs_min_w))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div().flex().flex_col().gap(px(6.0))
                            .child(
                                div().flex().items_center().gap(px(8.0))
                                    .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Jobs"))
                                    .child(status_dot(item.severity, 6.5, theme)),
                            )
                            .child(
                                div().flex().items_center().gap(px(14.0)).text_size(px(12.5))
                                    .child(
                                        div().flex().items_baseline().gap(px(4.0))
                                            .child(div().font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(active_cnt.to_string()))
                                            .child(div().text_color(theme.text_subtle).child("active")),
                                    )
                                    .child(
                                        div().flex().items_baseline().gap(px(4.0))
                                            .child(div().font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(total_jobs.to_string()))
                                            .child(div().text_color(theme.text_subtle).child("total")),
                                    ),
                            ),
                    )
                    .child(jobs_table),
            );
        } else {
            // Replica summary stats line (matching Aptakube: `1 desired  1 updated  1 ready  1 available`)
            let stat_pills: Vec<(i64, &'static str)> = match self.spec.kind.as_str() {
                "Deployment" => vec![
                    (raw.pointer("/spec/replicas").and_then(|v| v.as_i64()).unwrap_or(1), "desired"),
                    (raw.pointer("/status/updatedReplicas").and_then(|v| v.as_i64()).unwrap_or(0), "updated"),
                    (raw.pointer("/status/readyReplicas").and_then(|v| v.as_i64()).unwrap_or(0), "ready"),
                    (raw.pointer("/status/availableReplicas").and_then(|v| v.as_i64()).unwrap_or(0), "available"),
                ],
                "StatefulSet" => vec![
                    (raw.pointer("/spec/replicas").and_then(|v| v.as_i64()).unwrap_or(1), "desired"),
                    (raw.pointer("/status/currentReplicas").and_then(|v| v.as_i64()).unwrap_or(0), "current"),
                    (raw.pointer("/status/updatedReplicas").and_then(|v| v.as_i64()).unwrap_or(0), "updated"),
                    (raw.pointer("/status/readyReplicas").and_then(|v| v.as_i64()).unwrap_or(0), "ready"),
                ],
                "DaemonSet" => vec![
                    (raw.pointer("/status/desiredNumberScheduled").and_then(|v| v.as_i64()).unwrap_or(0), "desired"),
                    (raw.pointer("/status/currentNumberScheduled").and_then(|v| v.as_i64()).unwrap_or(0), "current"),
                    (raw.pointer("/status/updatedNumberScheduled").and_then(|v| v.as_i64()).unwrap_or(0), "updated"),
                    (raw.pointer("/status/numberReady").and_then(|v| v.as_i64()).unwrap_or(0), "ready"),
                    (raw.pointer("/status/numberAvailable").and_then(|v| v.as_i64()).unwrap_or(0), "available"),
                ],
                "ReplicaSet" => vec![
                    (raw.pointer("/spec/replicas").and_then(|v| v.as_i64()).unwrap_or(0), "desired"),
                    (raw.pointer("/status/replicas").and_then(|v| v.as_i64()).unwrap_or(0), "current"),
                    (raw.pointer("/status/readyReplicas").and_then(|v| v.as_i64()).unwrap_or(0), "ready"),
                    (raw.pointer("/status/availableReplicas").and_then(|v| v.as_i64()).unwrap_or(0), "available"),
                ],
                "Job" => vec![
                    (raw.pointer("/status/active").and_then(|v| v.as_i64()).unwrap_or(0), "active"),
                    (raw.pointer("/status/succeeded").and_then(|v| v.as_i64()).unwrap_or(0), "succeeded"),
                    (raw.pointer("/status/failed").and_then(|v| v.as_i64()).unwrap_or(0), "failed"),
                ],
                _ => Vec::new(),
            };

            let mut stats_row = div().flex().items_center().flex_wrap().gap(px(14.0)).text_size(px(12.5));
            for (val, lbl) in stat_pills {
                stats_row = stats_row.child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(4.0))
                        .child(div().font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(val.to_string()))
                        .child(div().text_color(theme.text_subtle).child(lbl)),
                );
            }

            let max_name_chars = self.related_pods.iter().map(|p| p.name.len()).max().unwrap_or(24);
            let max_node_chars = self
                .related_pods
                .iter()
                .filter_map(|p| p.raw.pointer("/spec/nodeName").and_then(|v| v.as_str()).map(|s| s.len()))
                .max()
                .unwrap_or(18);
            let name_col_w = ((max_name_chars as f32) * 7.5 + 24.0).clamp(220.0, 380.0);
            let node_col_w = ((max_node_chars as f32) * 7.5 + 24.0).clamp(180.0, 360.0);
            // Aptakube Workload Pods columns: Name, Ready, Status, CPU Usage, Memory Usage, Restarts, Last Restart, Last Restart Reason, Node, Pod IP, Age
            let pods_table_min_w = name_col_w + 64.0 + 105.0 + 155.0 + 155.0 + 72.0 + 100.0 + 160.0 + node_col_w + 115.0 + 70.0;
            page_min_w = pods_table_min_w + 32.0;

            let mut pods_table = div().flex().flex_col().w_full().min_w(px(pods_table_min_w));
            pods_table = pods_table.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(32.0))
                    .border_b_1()
                    .border_color(theme.border_default)
                    .text_size(px(13.5))
                    .text_color(theme.text_subtle)
                    .child(div().flex_1().min_w(px(name_col_w)).pr(px(8.0)).child("Name ↑"))
                    .child(div().w(px(64.0)).flex_shrink_0().pr(px(8.0)).child("Ready"))
                    .child(div().w(px(105.0)).flex_shrink_0().pr(px(8.0)).child("Status"))
                    .child(div().w(px(155.0)).flex_shrink_0().pr(px(8.0)).child("CPU Usage"))
                    .child(div().w(px(155.0)).flex_shrink_0().pr(px(8.0)).child("Memory Usage"))
                    .child(div().w(px(72.0)).flex_shrink_0().pr(px(8.0)).child("Restarts"))
                    .child(div().w(px(100.0)).flex_shrink_0().pr(px(8.0)).child("Last Restart"))
                    .child(div().w(px(160.0)).flex_shrink_0().pr(px(8.0)).child("Last Restart Reason"))
                    .child(div().w(px(node_col_w)).flex_shrink_0().pr(px(8.0)).child("Node"))
                    .child(div().w(px(115.0)).flex_shrink_0().pr(px(8.0)).child("Pod IP"))
                    .child(div().w(px(70.0)).flex_shrink_0().child("Age")),
            );

            if self.related_pods.is_empty() {
                pods_table = pods_table.child(
                    div()
                        .py(px(18.0))
                        .text_size(px(12.0))
                        .text_color(theme.text_subtle)
                        .child("No pods found for this workload."),
                );
            } else {
                let pod_spec = find_spec_by_kind("v1", "Pod", &[]).unwrap();
                let node_spec = find_spec_by_kind("v1", "Node", &[]).unwrap();
                for (i, pod) in self.related_pods.iter().enumerate() {
                    let oa = on_action.clone();
                    let (c, ns, nm, sp) = (pod.context.clone(), pod.namespace.clone(), pod.name.clone(), pod_spec.clone());
                    let ready_cnt = pod.containers.iter().filter(|cd| cd.ready).count();
                    let total_cnt = pod.containers.len();
                    let ready_color = if total_cnt > 0 && ready_cnt == total_cnt {
                        theme.success_text
                    } else {
                        theme.warning_text
                    };
                    let (_, _, status_color, _) = theme.severity_colors(pod.severity);
                    let last_restart = extract_pod_last_restart(&pod.raw);
                    let last_reason = extract_pod_last_restart_reason(&pod.raw);
                    let pod_node = pod.raw.pointer("/spec/nodeName").and_then(|v| v.as_str()).map(String::from);
                    let pod_ip = pod.raw.pointer("/status/podIP").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                    let pod_age = pod.created_at.map(format_age).unwrap_or_else(|| "-".to_string());

                    let cpu_cell = render_pod_metric_cell(
                        pod.cpu_usage_m.map(format_cpu_parts),
                        pod.cpu_usage_m,
                        pod.cpu_req_m,
                        pod.cpu_lim_m,
                        theme.dataviz_cpu,
                        theme,
                    );
                    let mem_cell = render_pod_metric_cell(
                        pod.mem_usage_bytes.map(format_bytes_parts),
                        pod.mem_usage_bytes.map(|v| v as f64),
                        pod.mem_req_bytes.map(|v| v as f64),
                        pod.mem_lim_bytes.map(|v| v as f64),
                        theme.dataviz_memory,
                        theme,
                    );

                    let node_el = if let Some(ref nn) = pod_node {
                        let oa_n = on_action.clone();
                        let (cn, nname, nsp) = (pod.context.clone(), nn.clone(), node_spec.clone());
                        div()
                            .id(("wl-pod-node-lk", i))
                            .w(px(node_col_w))
                            .flex_shrink_0()
                            .pr(px(8.0))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(theme.brand_400)
                            .hover(|s| s.underline())
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, w, cx| {
                                oa_n(DetailAction::OpenRelated { context: cn.clone(), namespace: None, name: nname.clone(), spec: nsp.clone() }, w, cx);
                            }))
                            .child(nn.clone())
                            .into_any_element()
                    } else {
                        div().w(px(node_col_w)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_subtle).child("-").into_any_element()
                    };

                    pods_table = pods_table.child(
                        div()
                            .id(("wl-pod-row", i))
                            .flex()
                            .items_center()
                            .h(px(36.0))
                            .border_b_1()
                            .border_color(theme.border_default)
                            .hover(|s| s.bg(theme.bg_muted))
                            .text_size(px(14.0))
                            .child(
                                div()
                                    .id(("wl-pod-link", i))
                                    .flex_1()
                                    .min_w(px(name_col_w))
                                    .pr(px(8.0))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_color(theme.brand_400)
                                    .hover(|s| s.underline())
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |_, _, window, cx| {
                                        oa(
                                            DetailAction::OpenRelated {
                                                context: c.clone(),
                                                namespace: ns.clone(),
                                                name: nm.clone(),
                                                spec: sp.clone(),
                                            },
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(pod.name.clone()),
                            )
                            .child(div().w(px(64.0)).flex_shrink_0().pr(px(8.0)).text_color(ready_color).child(format!("{ready_cnt}/{total_cnt}")))
                            .child(div().w(px(105.0)).flex_shrink_0().pr(px(8.0)).overflow_hidden().text_ellipsis().text_color(status_color).child(pod.status_text.clone()))
                            .child(div().w(px(155.0)).flex_shrink_0().pr(px(10.0)).child(cpu_cell))
                            .child(div().w(px(155.0)).flex_shrink_0().pr(px(10.0)).child(mem_cell))
                            .child(div().w(px(72.0)).flex_shrink_0().pr(px(8.0)).text_color(if pod.restarts > 0 { theme.text_default } else { theme.text_subtle }).child(pod.restarts.to_string()))
                            .child(div().w(px(100.0)).flex_shrink_0().pr(px(8.0)).text_color(if last_restart.is_some() { theme.warning_text } else { theme.text_subtle }).child(last_restart.unwrap_or_else(|| "-".to_string())))
                            .child(div().w(px(160.0)).flex_shrink_0().pr(px(8.0)).overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(theme.text_muted).child(last_reason.unwrap_or_else(|| "-".to_string())))
                            .child(node_el)
                            .child(div().w(px(115.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_muted).child(pod_ip))
                            .child(div().w(px(70.0)).flex_shrink_0().text_color(theme.text_subtle).child(pod_age)),
                    );
                }
            }

            scroll = scroll.child(
                div()
                    .w_full()
                    .min_w(px(pods_table_min_w))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div().flex().flex_col().gap(px(6.0))
                            .child(
                                div().flex().items_center().gap(px(8.0))
                                    .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Pods"))
                                    .child(status_dot(item.severity, 6.5, theme)),
                            )
                            .child(stats_row),
                    )
                    .child(pods_table),
            );
        }

        self.wrap_page_scroll(false, page_min_w, scroll, theme, cx)
    }

    /// Deployment Revisions sub-tab (owned ReplicaSets sorted by revision desc)
    fn render_revisions(
        &mut self,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut scroll = div()
            .id("det-revisions-scroll")
            .px(px(16.0))
            .py(px(14.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(12.0));

        let is_deployment = self.spec.kind == "Deployment";
        let current_rev = self
            .item
            .as_ref()
            .and_then(|i| i.annotations.get("deployment.kubernetes.io/revision"))
            .cloned();

        let rev_min_w = 920.0_f32;
        let mut table = div().flex().flex_col().flex_shrink_0().w_full().min_w(px(rev_min_w));
        table = table.child(
            div()
                .flex()
                .items_center()
                .h(px(32.0))
                .border_b_1()
                .border_color(theme.border_default)
                .text_size(px(12.0))
                .text_color(theme.text_subtle)
                .child(div().w(px(105.0)).flex_shrink_0().pr(px(8.0)).child("Revision"))
                .child(div().w(px(280.0)).flex_shrink_0().pr(px(8.0)).child(if is_deployment { "ReplicaSet" } else { "ControllerRevision" }))
                .when(is_deployment, |el| el.child(div().w(px(90.0)).flex_shrink_0().pr(px(8.0)).child("Replicas")))
                .child(div().flex_1().min_w_0().pr(px(8.0)).child("Images"))
                .child(div().w(px(80.0)).flex_shrink_0().child("Age")),
        );

        if self.revisions.is_empty() {
            table = table.child(
                div()
                    .py(px(18.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_subtle)
                    .child(format!("No revisions found for this {}.", self.spec.kind)),
            );
        } else {
            let rev_target_spec = if is_deployment {
                find_spec_by_kind("apps/v1", "ReplicaSet", &[]).unwrap()
            } else {
                ResourceSpec {
                    path: "apps/v1/ControllerRevision".to_string(),
                    group: "apps".to_string(),
                    version: "v1".to_string(),
                    kind: "ControllerRevision".to_string(),
                    plural: "controllerrevisions".to_string(),
                    title: "ControllerRevisions".to_string(),
                    namespaced: true,
                    shortcut: None,
                    is_helm_virtual: false,
                }
            };
            for (i, rs) in self.revisions.iter().enumerate() {
                let rev = if is_deployment {
                    rs.annotations
                        .get("deployment.kubernetes.io/revision")
                        .cloned()
                        .unwrap_or_else(|| "-".to_string())
                } else {
                    rs.raw
                        .get("revision")
                        .and_then(|v| v.as_i64())
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "-".to_string())
                };
                let is_current = if is_deployment {
                    current_rev.as_deref() == Some(rev.as_str()) || (current_rev.is_none() && i == 0)
                } else {
                    i == 0
                };
                let desired = rs.raw.pointer("/spec/replicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let ready = rs.raw.pointer("/status/readyReplicas").and_then(|v| v.as_i64()).unwrap_or(0);
                let images_ptr = if is_deployment {
                    "/spec/template/spec/containers"
                } else {
                    "/data/spec/template/spec/containers"
                };
                let images: String = rs
                    .raw
                    .pointer(images_ptr)
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|c| c.get("image").and_then(|v| v.as_str()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let age = rs.created_at.map(format_age).unwrap_or_else(|| "-".to_string());
                let oa = on_action.clone();
                let (ctx, ns, nm, sp) = (rs.context.clone(), rs.namespace.clone(), rs.name.clone(), rev_target_spec.clone());

                table = table.child(
                    div()
                        .id(("rev-row", i))
                        .flex()
                        .items_center()
                        .h(px(34.0))
                        .border_b_1()
                        .border_color(theme.border_subtle)
                        .hover(|s| s.bg(theme.bg_hover))
                        .text_size(px(12.5))
                        .child(
                            div()
                                .w(px(105.0))
                                .flex_shrink_0()
                                .pr(px(8.0))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(div().font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(format!("#{rev}")))
                                .when(is_current, |el| {
                                    el.child(
                                        div()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(theme.success_bg_subtle)
                                            .text_color(theme.success_text)
                                            .text_size(px(10.0))
                                            .child("Current"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id(("rev-rs-lk", i))
                                .w(px(280.0))
                                .flex_shrink_0()
                                .pr(px(8.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_color(theme.brand_400)
                                .hover(|s| s.underline())
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, w, cx| {
                                    oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: ns.clone(), name: nm.clone(), spec: sp.clone() }, w, cx);
                                }))
                                .child(rs.name.clone()),
                        )
                        .when(is_deployment, |el| {
                            el.child(
                                div()
                                    .w(px(90.0))
                                    .flex_shrink_0()
                                    .pr(px(8.0))
                                    .text_color(if desired > 0 && ready == desired { theme.success_text } else { theme.text_subtle })
                                    .child(format!("{ready}/{desired}")),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .pr(px(8.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .font_family(crate::theme::MONO_FONT)
                                .text_size(px(11.5))
                                .text_color(theme.text_muted)
                                .child(images),
                        )
                        .child(div().w(px(80.0)).flex_shrink_0().text_color(theme.text_subtle).child(age)),
                );
            }
        }

        scroll = scroll.child(table);
        self.wrap_page_scroll(true, rev_min_w + 32.0, scroll, theme, cx)
    }

    /// Aptakube-exact Pod Overview layout:
    /// 1) Collapsible 3-column Owner & References | Labels | Annotations box
    /// 2) Borderless Pod Metadata grid (Phase, Conditions, Start Time | Pod IP | Node | Service Account, QoS)
    /// 3) Scheduling section (Node Selector, Topology Spread Constraints cards, Tolerations)
    /// 4) Containers section (aptakube-exact cards with Status, Shell/PF icons, Restart info, live CPU & Memory Usage + Allocation)
    fn render_pod_overview(
        &mut self,
        item: &ResourceItem,
        raw: &Value,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut scroll = div()
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(22.0));

        // 1. Collect Pod references (ServiceAccount, PriorityClass, ConfigMaps, Secrets, PVCs)
        let sa_name = raw
            .pointer("/spec/serviceAccountName")
            .or_else(|| raw.pointer("/spec/serviceAccount"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from);
        let priority_class = raw
            .pointer("/spec/priorityClassName")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from);

        let mut ref_configmaps = BTreeSet::new();
        let mut ref_secrets = BTreeSet::new();
        let mut ref_pvcs = BTreeSet::new();
        if let Some(vols) = raw.pointer("/spec/volumes").and_then(|v| v.as_array()) {
            for v in vols {
                if let Some(n) = v.pointer("/configMap/name").and_then(|x| x.as_str()) {
                    ref_configmaps.insert(n.to_string());
                }
                if let Some(n) = v.pointer("/secret/secretName").and_then(|x| x.as_str()) {
                    ref_secrets.insert(n.to_string());
                }
                if let Some(n) = v.pointer("/persistentVolumeClaim/claimName").and_then(|x| x.as_str()) {
                    ref_pvcs.insert(n.to_string());
                }
                if let Some(sources) = v.pointer("/projected/sources").and_then(|x| x.as_array()) {
                    for src in sources {
                        if let Some(n) = src.pointer("/configMap/name").and_then(|x| x.as_str()) {
                            ref_configmaps.insert(n.to_string());
                        }
                        if let Some(n) = src.pointer("/secret/name").and_then(|x| x.as_str()) {
                            ref_secrets.insert(n.to_string());
                        }
                    }
                }
            }
        }
        for ptr in ["/spec/containers", "/spec/initContainers"] {
            if let Some(cs) = raw.pointer(ptr).and_then(|v| v.as_array()) {
                for c in cs {
                    if let Some(efs) = c.get("envFrom").and_then(|v| v.as_array()) {
                        for ef in efs {
                            if let Some(n) = ef.pointer("/configMapRef/name").and_then(|x| x.as_str()) {
                                ref_configmaps.insert(n.to_string());
                            }
                            if let Some(n) = ef.pointer("/secretRef/name").and_then(|x| x.as_str()) {
                                ref_secrets.insert(n.to_string());
                            }
                        }
                    }
                    if let Some(envs) = c.get("env").and_then(|v| v.as_array()) {
                        for e in envs {
                            if let Some(n) = e.pointer("/valueFrom/configMapKeyRef/name").and_then(|x| x.as_str()) {
                                ref_configmaps.insert(n.to_string());
                            }
                            if let Some(n) = e.pointer("/valueFrom/secretKeyRef/name").and_then(|x| x.as_str()) {
                                ref_secrets.insert(n.to_string());
                            }
                        }
                    }
                }
            }
        }
        if let Some(ips) = raw.pointer("/spec/imagePullSecrets").and_then(|v| v.as_array()) {
            for s in ips {
                if let Some(n) = s.get("name").and_then(|x| x.as_str()) {
                    ref_secrets.insert(n.to_string());
                }
            }
        }

        // Collapsible 3-column Owner & References | Labels | Annotations box
        let labels_vec: Vec<(String, String)> = item.labels.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let annos_vec: Vec<(String, String)> = item.annotations.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let l_limit = if self.show_all_labels { labels_vec.len() } else { 3.min(labels_vec.len()) };
        let a_limit = if self.show_all_annotations { annos_vec.len() } else { 3.min(annos_vec.len()) };
        let l_extra = labels_vec.len().saturating_sub(l_limit);
        let a_extra = annos_vec.len().saturating_sub(a_limit);
        let has_refs = !item.owner_refs.is_empty()
            || sa_name.is_some()
            || priority_class.is_some()
            || !ref_configmaps.is_empty()
            || !ref_secrets.is_empty()
            || !ref_pvcs.is_empty();

        let top_meta_box = div()
            .w_full()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border_default)
            .bg(theme.bg_default)
            .p(px(10.0))
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(
                div()
                    .id("pod-meta-collapse")
                    .size(px(20.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(theme.bg_hover))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .flex_shrink_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.labels_collapsed = !this.labels_collapsed;
                        cx.notify();
                    }))
                    .child(icon_svg(
                        if self.labels_collapsed { "icons/chevron-right.svg" } else { "icons/chevron-down.svg" },
                        12.0,
                        theme.icon_muted,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .when(self.labels_collapsed, |el| {
                        el.items_center()
                            .gap(px(14.0))
                            .text_size(px(12.0))
                            .text_color(theme.text_subtle)
                            .child(format!("Owner & References"))
                            .child(format!("Labels ({})", labels_vec.len()))
                            .child(format!("Annotations ({})", annos_vec.len()))
                    })
                    .when(!self.labels_collapsed, |el| {
                        let mut row = el;
                        // Column 1: Owner & References
                        if has_refs {
                            let mut ref_col = div()
                                .w(px(225.0))
                                .flex_shrink_0()
                                .pr(px(12.0))
                                .border_r_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(8.0));

                            if !item.owner_refs.is_empty() {
                                let mut owner_sec = div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Owner"));
                                for (oi, oref) in item.owner_refs.iter().enumerate() {
                                    let label = format!("{}: {}", oref.kind, oref.name);
                                    if let Some(sp) = find_spec_by_kind(&oref.api_version, &oref.kind, &[]) {
                                        let oa = on_action.clone();
                                        let (ctx, ns, nm) = (self.context.clone(), self.namespace.clone(), oref.name.clone());
                                        owner_sec = owner_sec.child(
                                            div()
                                                .id(("pod-owner-lk", oi))
                                                .text_size(px(12.0))
                                                .text_color(theme.brand_400)
                                                .hover(|s| s.underline())
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .whitespace_nowrap()
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |_, _, w, cx| {
                                                    oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: ns.clone(), name: nm.clone(), spec: sp.clone() }, w, cx);
                                                }))
                                                .child(label),
                                        );
                                    } else {
                                        owner_sec = owner_sec.child(div().text_size(px(12.0)).text_color(theme.text_default).child(label));
                                    }
                                }
                                ref_col = ref_col.child(owner_sec);
                            }

                            let mut refs_sec = div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("References"));
                            let mut any_ref = false;

                            if let Some(ref sa) = sa_name {
                                any_ref = true;
                                refs_sec = refs_sec.child(render_ref_group(
                                    "ServiceAccount",
                                    "v1",
                                    "ServiceAccount",
                                    &[sa.clone()],
                                    true,
                                    &self.context,
                                    self.namespace.as_deref(),
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                            if let Some(ref pc) = priority_class {
                                any_ref = true;
                                refs_sec = refs_sec.child(render_ref_group(
                                    "PriorityClass",
                                    "scheduling.k8s.io/v1",
                                    "PriorityClass",
                                    &[pc.clone()],
                                    false,
                                    &self.context,
                                    None,
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                            if !ref_configmaps.is_empty() {
                                any_ref = true;
                                let list: Vec<String> = ref_configmaps.iter().cloned().collect();
                                refs_sec = refs_sec.child(render_ref_group(
                                    "ConfigMaps",
                                    "v1",
                                    "ConfigMap",
                                    &list,
                                    true,
                                    &self.context,
                                    self.namespace.as_deref(),
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                            if !ref_secrets.is_empty() {
                                any_ref = true;
                                let list: Vec<String> = ref_secrets.iter().cloned().collect();
                                refs_sec = refs_sec.child(render_ref_group(
                                    "Secrets",
                                    "v1",
                                    "Secret",
                                    &list,
                                    true,
                                    &self.context,
                                    self.namespace.as_deref(),
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                            if !ref_pvcs.is_empty() {
                                any_ref = true;
                                let list: Vec<String> = ref_pvcs.iter().cloned().collect();
                                refs_sec = refs_sec.child(render_ref_group(
                                    "PersistentVolumeClaims",
                                    "v1",
                                    "PersistentVolumeClaim",
                                    &list,
                                    true,
                                    &self.context,
                                    self.namespace.as_deref(),
                                    theme,
                                    on_action.clone(),
                                    cx,
                                ));
                            }
                            if any_ref {
                                ref_col = ref_col.child(refs_sec);
                            }
                            row = row.child(ref_col);
                        }

                        // Column 2: Labels
                        let mut l_col = div()
                            .w(px(230.0))
                            .flex_shrink_0()
                            .px(px(12.0))
                            .border_r_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).pb(px(2.0)).child("Labels"));
                        if labels_vec.is_empty() {
                            l_col = l_col.child(div().text_size(px(12.0)).text_color(theme.text_placeholder).child("-"));
                        } else {
                            for (k, v) in labels_vec.iter().take(l_limit) {
                                l_col = l_col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(12.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(div().text_color(theme.text_default).child(format!("{k}:")))
                                        .child(div().text_color(theme.text_subtle).overflow_hidden().text_ellipsis().child(v.clone())),
                                );
                            }
                            if l_extra > 0 || (self.show_all_labels && labels_vec.len() > 3) {
                                l_col = l_col.child(
                                    div()
                                        .id("pod-labels-more")
                                        .pt(px(2.0))
                                        .text_size(px(11.5))
                                        .text_color(theme.text_subtle)
                                        .hover(|s| s.text_color(theme.text_default))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_all_labels = !this.show_all_labels;
                                            cx.notify();
                                        }))
                                        .child(if self.show_all_labels { "Show less".to_string() } else { format!("+{l_extra} more") }),
                                );
                            }
                        }

                        // Column 3: Annotations
                        let mut a_col = div()
                            .flex_1()
                            .min_w_0()
                            .pl(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).pb(px(2.0)).child("Annotations"));
                        if annos_vec.is_empty() {
                            a_col = a_col.child(div().text_size(px(12.0)).text_color(theme.text_placeholder).child("-"));
                        } else {
                            for (k, v) in annos_vec.iter().take(a_limit) {
                                a_col = a_col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(12.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(div().text_color(theme.text_default).child(format!("{k}:")))
                                        .child(div().text_color(theme.text_subtle).overflow_hidden().text_ellipsis().child(v.clone())),
                                );
                            }
                            if a_extra > 0 || (self.show_all_annotations && annos_vec.len() > 3) {
                                a_col = a_col.child(
                                    div()
                                        .id("pod-annos-more")
                                        .pt(px(2.0))
                                        .text_size(px(11.5))
                                        .text_color(theme.text_subtle)
                                        .hover(|s| s.text_color(theme.text_default))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_all_annotations = !this.show_all_annotations;
                                            cx.notify();
                                        }))
                                        .child(if self.show_all_annotations { "Show less".to_string() } else { format!("+{a_extra} more") }),
                                );
                            }
                        }

                        row.child(l_col).child(a_col)
                    }),
            );
        scroll = scroll.child(top_meta_box);

        // 2. Borderless Pod Metadata Grid
        let phase = raw.pointer("/status/phase").and_then(|v| v.as_str()).unwrap_or("Unknown").to_string();
        let (_, _, phase_color, _) = theme.severity_colors(item.severity);
        let conds_list: Vec<(String, bool)> = raw
            .pointer("/status/conditions")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| {
                        let ct = c.get("type")?.as_str()?;
                        let st = c.get("status")?.as_str()?;
                        Some((ct.to_string(), st == "True"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let start_time = raw
            .pointer("/status/startTime")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| format_age(dt.with_timezone(&Utc)))
            .unwrap_or_else(|| "-".to_string());
        let pod_ip = raw.pointer("/status/podIP").and_then(|v| v.as_str()).unwrap_or("-").to_string();
        let node_name = raw.pointer("/spec/nodeName").and_then(|v| v.as_str()).map(String::from);
        let qos = raw.pointer("/status/qosClass").and_then(|v| v.as_str()).unwrap_or("-").to_string();

        let node_cell = if let Some(ref nn) = node_name {
            let oa = on_action.clone();
            let (ctx, nm) = (self.context.clone(), nn.clone());
            let node_sp = find_spec_by_kind("v1", "Node", &[]).unwrap();
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Node"))
                .child(
                    div()
                        .id("pod-node-link")
                        .text_size(px(13.0))
                        .text_color(theme.brand_400)
                        .hover(|s| s.underline())
                        .cursor_pointer()
                        .overflow_hidden()
                        .text_ellipsis()
                        .on_click(cx.listener(move |_, _, w, cx| {
                            oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: None, name: nm.clone(), spec: node_sp.clone() }, w, cx);
                        }))
                        .child(nn.clone()),
                )
        } else {
            node_grid_field("Node", "-".to_string(), theme)
        };

        let sa_cell = if let Some(ref sa) = sa_name {
            let oa = on_action.clone();
            let (ctx, ns, nm) = (self.context.clone(), self.namespace.clone(), sa.clone());
            let sa_sp = find_spec_by_kind("v1", "ServiceAccount", &[]).unwrap();
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Service Account"))
                .child(
                    div()
                        .id("pod-sa-link")
                        .text_size(px(13.0))
                        .text_color(theme.brand_400)
                        .hover(|s| s.underline())
                        .cursor_pointer()
                        .overflow_hidden()
                        .text_ellipsis()
                        .on_click(cx.listener(move |_, _, w, cx| {
                            oa(DetailAction::OpenRelated { context: ctx.clone(), namespace: ns.clone(), name: nm.clone(), spec: sa_sp.clone() }, w, cx);
                        }))
                        .child(sa.clone()),
                )
        } else {
            node_grid_field("Service Account", "-".to_string(), theme)
        };

        scroll = scroll.child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.0))
                .px(px(2.0))
                .child(
                    div().flex().flex_col().gap(px(3.0))
                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Phase"))
                        .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(phase_color).child(phase)),
                )
                .child(
                    div().flex().flex_col().gap(px(3.0))
                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Conditions"))
                        .child(if conds_list.is_empty() {
                            div().text_size(px(13.0)).text_color(theme.text_subtle).child("-").into_any_element()
                        } else {
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(10.0))
                                .children(conds_list.into_iter().map(|(ct, is_true)| {
                                    div()
                                        .text_size(px(13.0))
                                        .text_color(if is_true { theme.text_default } else { theme.warning_text })
                                        .child(ct)
                                }))
                                .into_any_element()
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(16.0))
                        .child(node_grid_field("Start Time", start_time, theme))
                        .child(node_grid_field("Pod IP", pod_ip, theme))
                        .child(node_cell)
                        .child(sa_cell),
                )
                .child(node_grid_field("Quality of Service (QOS)", qos, theme)),
        );

        // 3. Scheduling Section (Node Selector, Topology Spread Constraints, Tolerations)
        let node_sel = raw.pointer("/spec/nodeSelector").and_then(|v| v.as_object());
        let topo_spread = raw.pointer("/spec/topologySpreadConstraints").and_then(|v| v.as_array());
        let tolerations = raw.pointer("/spec/tolerations").and_then(|v| v.as_array());
        let has_sched = node_sel.map(|m| !m.is_empty()).unwrap_or(false)
            || topo_spread.map(|a| !a.is_empty()).unwrap_or(false)
            || tolerations.map(|a| !a.is_empty()).unwrap_or(false);

        if has_sched {
            let mut sched = div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .px(px(2.0))
                .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Scheduling"));

            if let Some(ns_map) = node_sel.filter(|m| !m.is_empty()) {
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Node Selector"));
                for (k, v) in ns_map {
                    col = col.child(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .text_size(px(12.5))
                            .child(div().text_color(theme.text_default).child(format!("{k}:")))
                            .child(div().text_color(theme.text_subtle).child(v.as_str().unwrap_or("").to_string())),
                    );
                }
                sched = sched.child(col);
            }

            if let Some(arr) = topo_spread.filter(|a| !a.is_empty()) {
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Topology Spread Constraints"));
                for tsc in arr {
                    let key = tsc.get("topologyKey").and_then(|v| v.as_str()).unwrap_or("-");
                    let skew = tsc.get("maxSkew").and_then(|v| v.as_i64()).unwrap_or(1);
                    let when_u = tsc.get("whenUnsatisfiable").and_then(|v| v.as_str()).unwrap_or("-");
                    let sel_labels: Vec<(String, String)> = tsc
                        .pointer("/labelSelector/matchLabels")
                        .and_then(|v| v.as_object())
                        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect())
                        .unwrap_or_default();

                    let mut card = div()
                        .max_w(px(380.0))
                        .p(px(12.0))
                        .rounded(px(8.0))
                        .bg(theme.bg_default)
                        .border_1()
                        .border_color(theme.border_default)
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(div().text_size(px(12.5)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_strong).child(key.to_string()))
                        .child(
                            div().flex().gap(px(4.0)).text_size(px(12.0))
                                .child(div().text_color(theme.text_subtle).child("maxSkew:"))
                                .child(div().text_color(theme.text_default).child(skew.to_string())),
                        )
                        .child(
                            div().flex().gap(px(4.0)).text_size(px(12.0))
                                .child(div().text_color(theme.text_subtle).child("whenUnsatisfiable:"))
                                .child(div().text_color(theme.text_default).child(when_u.to_string())),
                        );
                    if !sel_labels.is_empty() {
                        card = card.child(div().pt(px(3.0)).text_size(px(11.0)).text_color(theme.text_subtle).child("Selector Labels"));
                        for (sk, sv) in sel_labels {
                            card = card.child(
                                div().flex().gap(px(4.0)).text_size(px(12.0))
                                    .child(div().text_color(theme.text_default).child(format!("{sk}:")))
                                    .child(div().text_color(theme.text_subtle).child(sv)),
                            );
                        }
                    }
                    col = col.child(card);
                }
                sched = sched.child(col);
            }

            if let Some(arr) = tolerations.filter(|a| !a.is_empty()) {
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Tolerations"));
                for tol in arr {
                    let key = tol.get("key").and_then(|v| v.as_str()).unwrap_or("*");
                    let op = tol.get("operator").and_then(|v| v.as_str()).unwrap_or("Equal");
                    let val = tol.get("value").and_then(|v| v.as_str()).unwrap_or("");
                    let eff = tol.get("effect").and_then(|v| v.as_str()).unwrap_or("");
                    let secs = tol.get("tolerationSeconds").and_then(|v| v.as_i64());
                    let mut line = if op == "Exists" {
                        format!("{key}: Exists")
                    } else {
                        format!("{key}={val}")
                    };
                    if !eff.is_empty() {
                        line.push_str(&format!(" ({eff})"));
                    }
                    if let Some(s) = secs {
                        line.push_str(&format!(" for {s}s"));
                    }
                    col = col.child(div().text_size(px(12.0)).text_color(theme.text_default).child(line));
                }
                sched = sched.child(col);
            }

            scroll = scroll.child(sched);
        }

        // 4. Containers (and Init Containers if any) — Aptakube-exact cards
        for (section_label, spec_ptr, status_ptr) in [
            ("Init Containers", "/spec/initContainers", "/status/initContainerStatuses"),
            ("Containers", "/spec/containers", "/status/containerStatuses"),
        ] {
            let Some(cs) = raw.pointer(spec_ptr).and_then(|v| v.as_array()).filter(|a| !a.is_empty()) else {
                continue;
            };
            let statuses = raw.pointer(status_ptr).and_then(|v| v.as_array());
            let mut cards_row = div().flex().flex_wrap().gap(px(14.0));

            for (idx, c) in cs.iter().enumerate() {
                let cname = c.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let image = c.get("image").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let st = statuses.and_then(|arr| arr.iter().find(|s| s.get("name").and_then(|v| v.as_str()) == Some(&cname)));
                let ready = st.and_then(|s| s.get("ready")).and_then(|v| v.as_bool()).unwrap_or(false);
                let started = st.and_then(|s| s.get("started")).and_then(|v| v.as_bool()).unwrap_or(false);
                let restarts = st.and_then(|s| s.get("restartCount")).and_then(|v| v.as_i64()).unwrap_or(0);

                let (state_label, state_sev) = if let Some(s) = st {
                    if s.pointer("/state/running").is_some() {
                        ("Running".to_string(), StatusSeverity::Healthy)
                    } else if let Some(r) = s.pointer("/state/waiting/reason").and_then(|v| v.as_str()) {
                        (r.to_string(), if r == "ContainerCreating" { StatusSeverity::Progressing } else { StatusSeverity::Error })
                    } else if let Some(r) = s.pointer("/state/terminated/reason").and_then(|v| v.as_str()) {
                        (r.to_string(), if r == "Completed" { StatusSeverity::Neutral } else { StatusSeverity::Error })
                    } else {
                        ("Unknown".to_string(), StatusSeverity::Neutral)
                    }
                } else {
                    ("Pending".to_string(), StatusSeverity::Warning)
                };
                let (_, _, state_color, _) = theme.severity_colors(state_sev);

                let last_term = st.and_then(|s| s.pointer("/lastState/terminated"));
                let restart_reason = last_term.map(|lt| {
                    let r = lt.get("reason").and_then(|v| v.as_str()).unwrap_or("Unknown");
                    match lt.get("exitCode").and_then(|v| v.as_i64()) {
                        Some(code) => format!("{r} ({code})"),
                        None => r.to_string(),
                    }
                });
                let last_restart_age = last_term
                    .and_then(|lt| lt.get("finishedAt"))
                    .and_then(|v| v.as_str())
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| format_age(dt.with_timezone(&Utc)));

                let cpu_req = c.pointer("/resources/requests/cpu").and_then(|v| v.as_str()).and_then(parse_cpu_millicores);
                let cpu_lim = c.pointer("/resources/limits/cpu").and_then(|v| v.as_str()).and_then(parse_cpu_millicores);
                let mem_req = c.pointer("/resources/requests/memory").and_then(|v| v.as_str()).and_then(parse_memory_bytes);
                let mem_lim = c.pointer("/resources/limits/memory").and_then(|v| v.as_str()).and_then(parse_memory_bytes);
                let live = self.container_metrics.get(&cname).copied();
                let live_cpu = live.map(|(cm, _)| cm);
                let live_mem = live.map(|(_, mb)| mb);

                let first_port = c
                    .pointer("/ports/0/containerPort")
                    .and_then(|v| v.as_u64())
                    .map(|p| p as u16);

                let cname_tab = cname.clone();
                let oa_sh = on_action.clone();
                let (ctx_sh, ns_sh, pod_sh, ctr_sh) = (
                    self.context.clone(),
                    self.namespace.clone().unwrap_or_default(),
                    self.name.clone(),
                    cname.clone(),
                );

                let card = div()
                    .w(px(360.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_card)
                    .border_1()
                    .border_color(theme.border_default)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    // Header: icon + container name (clickable -> Container tab) + image
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!("pod-ctr-hdr-{section_label}-{idx}")))
                            .px(px(14.0))
                            .py(px(10.0))
                            .border_b_1()
                            .border_color(theme.border_subtle)
                            .hover(|s| s.bg(theme.bg_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_container_tab = Some(cname_tab.clone());
                                cx.notify();
                            }))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(icon_svg("icons/layers.svg", 13.5, theme.icon_muted))
                                    .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_strong).child(cname.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_subtle)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(image),
                            ),
                    )
                    // Body: Status + quick icons + Restarts + CPU/Memory live usage
                    .child(
                        div()
                            .p(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            // Status + quick action icons
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div().flex().flex_col().gap(px(2.0))
                                            .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Status"))
                                            .child(
                                                div().flex().items_center().gap(px(8.0)).text_size(px(12.5))
                                                    .child(div().font_weight(gpui::FontWeight::MEDIUM).text_color(state_color).child(state_label))
                                                    .when(started, |el| el.child(div().text_color(theme.text_default).child("Started")))
                                                    .when(ready, |el| el.child(div().text_color(theme.text_default).child("Ready"))),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                btn_ghost(gpui::SharedString::from(format!("ctr-sh-ic-{section_label}-{idx}")), theme)
                                                    .size(px(26.0))
                                                    .p_0()
                                                    .on_click(cx.listener(move |_, _, window, cx| {
                                                        oa_sh(
                                                            DetailAction::OpenShell {
                                                                context: ctx_sh.clone(),
                                                                namespace: ns_sh.clone(),
                                                                pod: pod_sh.clone(),
                                                                container: Some(ctr_sh.clone()),
                                                            },
                                                            window,
                                                            cx,
                                                        );
                                                    }))
                                                    .child(icon_svg("icons/terminal.svg", 14.0, theme.icon_default)),
                                            )
                                            .when_some(first_port, |el, fp| {
                                                let oa_pf = on_action.clone();
                                                let (ctx_p, ns_p, nm_p) = (self.context.clone(), self.namespace.clone().unwrap_or_default(), self.name.clone());
                                                el.child(
                                                    btn_ghost(gpui::SharedString::from(format!("ctr-pf-ic-{section_label}-{idx}")), theme)
                                                        .size(px(26.0))
                                                        .p_0()
                                                        .on_click(cx.listener(move |_, _, window, cx| {
                                                            oa_pf(
                                                                DetailAction::OpenPortForward {
                                                                    context: ctx_p.clone(),
                                                                    namespace: ns_p.clone(),
                                                                    kind: "Pod".to_string(),
                                                                    name: nm_p.clone(),
                                                                    port: fp,
                                                                },
                                                                window,
                                                                cx,
                                                            );
                                                        }))
                                                        .child(icon_svg("icons/plug.svg", 14.0, theme.icon_default)),
                                                )
                                            }),
                                    ),
                            )
                            // Restarts row (shown when restarts > 0 or last_term exists)
                            .when(restarts > 0 || restart_reason.is_some(), |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_start()
                                        .gap(px(14.0))
                                        .child(
                                            div().flex_1().flex().flex_col().gap(px(2.0))
                                                .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Restart Reason"))
                                                .child(div().text_size(px(12.5)).text_color(theme.text_default).child(restart_reason.unwrap_or_else(|| "-".to_string()))),
                                        )
                                        .child(
                                            div().w(px(86.0)).flex().flex_col().gap(px(2.0))
                                                .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Last Restart"))
                                                .child(div().text_size(px(12.5)).text_color(theme.text_default).child(last_restart_age.unwrap_or_else(|| "-".to_string()))),
                                        )
                                        .child(
                                            div().w(px(58.0)).flex().flex_col().gap(px(2.0))
                                                .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Restarts"))
                                                .child(div().text_size(px(12.5)).text_color(theme.text_default).child(restarts.to_string())),
                                        ),
                                )
                            })
                            .child(div().h(px(1.0)).bg(theme.border_subtle))
                            // 2-column CPU Usage & Memory Usage
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(16.0))
                                    .child(render_container_usage_col(
                                        "CPU Usage",
                                        "icons/cpu.svg",
                                        live_cpu.map(format_cpu_parts),
                                        live_cpu,
                                        cpu_req,
                                        cpu_lim,
                                        cpu_req.map(format_cpu),
                                        cpu_lim.map(format_cpu),
                                        theme.dataviz_cpu,
                                        theme,
                                    ))
                                    .child(render_container_usage_col(
                                        "Memory Usage",
                                        "icons/hard-drive.svg",
                                        live_mem.map(format_bytes_parts),
                                        live_mem.map(|v| v as f64),
                                        mem_req.map(|v| v as f64),
                                        mem_lim.map(|v| v as f64),
                                        mem_req.map(format_bytes),
                                        mem_lim.map(format_bytes),
                                        theme.dataviz_memory,
                                        theme,
                                    )),
                            ),
                    );

                cards_row = cards_row.child(card);
            }

            scroll = scroll.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(section_label))
                    .child(cards_row),
            );
        }

        div()
            .id("det-overview-scroll")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .child(scroll)
    }

    /// Per-container detail sub-tab (when clicking a container tab like `coredns` in Pod Detail)
    fn render_container_detail(
        &mut self,
        container_name: &str,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut scroll = div()
            .w_full()
            .px(px(16.0))
            .py(px(14.0))
            .flex()
            .flex_col()
            .gap(px(18.0));

        let Some(ref raw) = self.raw else {
            return div().id("det-container-scroll").size_full().overflow_y_scroll().child(scroll);
        };
        let mut found_spec: Option<&Value> = None;
        for ptr in ["/spec/containers", "/spec/initContainers"] {
            if let Some(arr) = raw.pointer(ptr).and_then(|v| v.as_array()) {
                if let Some(c) = arr.iter().find(|c| c.get("name").and_then(|v| v.as_str()) == Some(container_name)) {
                    found_spec = Some(c);
                    break;
                }
            }
        }
        let Some(c) = found_spec else {
            return div()
                .id("det-container-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(scroll.child(div().text_size(px(12.5)).text_color(theme.text_subtle).child("Container not found.")));
        };

        let image = c.get("image").and_then(|v| v.as_str()).unwrap_or("-").to_string();
        let pull_policy = c.get("imagePullPolicy").and_then(|v| v.as_str()).unwrap_or("-").to_string();
        let oa_sh = on_action.clone();
        let (ctx_s, ns_s, pod_s, ctr_s) = (
            self.context.clone(),
            self.namespace.clone().unwrap_or_default(),
            self.name.clone(),
            container_name.to_string(),
        );

        scroll = scroll.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div().flex().flex_wrap().gap(px(24.0))
                        .child(meta_field("Image", image, true, theme))
                        .child(meta_field("Image Pull Policy", pull_policy, false, theme)),
                )
                .child(
                    btn_outline("ctr-tab-shell", "Open Shell", theme)
                        .h(px(28.0))
                        .px(px(10.0))
                        .text_size(px(12.5))
                        .on_click(cx.listener(move |_, _, w, cx| {
                            oa_sh(
                                DetailAction::OpenShell {
                                    context: ctx_s.clone(),
                                    namespace: ns_s.clone(),
                                    pod: pod_s.clone(),
                                    container: Some(ctr_s.clone()),
                                },
                                w,
                                cx,
                            );
                        })),
                ),
        );

        // Ports
        if let Some(ports) = c.get("ports").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
            let mut row = div().flex().flex_wrap().gap(px(8.0));
            for (pi, p) in ports.iter().enumerate() {
                if let Some(cp) = p.get("containerPort").and_then(|v| v.as_u64()) {
                    let pname = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let proto = p.get("protocol").and_then(|v| v.as_str()).unwrap_or("TCP");
                    let label = if pname.is_empty() {
                        format!("Forward :{cp}/{proto}")
                    } else {
                        format!("Forward {pname} (:{cp}/{proto})")
                    };
                    let oa_pf = on_action.clone();
                    let (ctx_p, ns_p, nm_p) = (self.context.clone(), self.namespace.clone().unwrap_or_default(), self.name.clone());
                    row = row.child(
                        btn_outline(gpui::SharedString::from(format!("ctr-tab-pf-{pi}")), label, theme)
                            .h(px(28.0))
                            .px(px(10.0))
                            .text_size(px(12.5))
                            .on_click(cx.listener(move |_, _, w, cx| {
                                oa_pf(
                                    DetailAction::OpenPortForward {
                                        context: ctx_p.clone(),
                                        namespace: ns_p.clone(),
                                        kind: "Pod".to_string(),
                                        name: nm_p.clone(),
                                        port: cp as u16,
                                    },
                                    w,
                                    cx,
                                );
                            })),
                    );
                }
            }
            scroll = scroll.child(
                div().flex().flex_col().gap(px(8.0))
                    .child(section_title("Ports", theme))
                    .child(row),
            );
        }

        // Command & Args
        let cmd = c.get("command").and_then(|v| v.as_array());
        let args = c.get("args").and_then(|v| v.as_array());
        if cmd.is_some() || args.is_some() {
            let mut box_el = card_container(theme).p(px(12.0)).flex().flex_col().gap(px(8.0));
            if let Some(arr) = cmd {
                let s = arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" ");
                box_el = box_el.child(meta_field("Command", s, true, theme));
            }
            if let Some(arr) = args {
                let s = arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" ");
                box_el = box_el.child(meta_field("Args", s, true, theme));
            }
            scroll = scroll.child(box_el);
        }

        // Environment Variables
        if let Some(envs) = c.get("env").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
            let mut env_card = card_container(theme).flex().flex_col().overflow_hidden().child(
                div().px(px(12.0)).py(px(8.0)).border_b_1().border_color(theme.border_card)
                    .child(section_title(&format!("Environment ({})", envs.len()), theme)),
            );
            for e in envs {
                let k = e.get("name").and_then(|v| v.as_str()).unwrap_or("-");
                let val = if let Some(v) = e.get("value").and_then(|v| v.as_str()) {
                    v.to_string()
                } else if let Some(fp) = e.pointer("/valueFrom/fieldRef/fieldPath").and_then(|v| v.as_str()) {
                    format!("fieldRef: {fp}")
                } else if let Some(cm) = e.pointer("/valueFrom/configMapKeyRef/name").and_then(|v| v.as_str()) {
                    let ck = e.pointer("/valueFrom/configMapKeyRef/key").and_then(|v| v.as_str()).unwrap_or("");
                    format!("configMap: {cm}/{ck}")
                } else if let Some(sec) = e.pointer("/valueFrom/secretKeyRef/name").and_then(|v| v.as_str()) {
                    let sk = e.pointer("/valueFrom/secretKeyRef/key").and_then(|v| v.as_str()).unwrap_or("");
                    format!("secret: {sec}/{sk}")
                } else {
                    "-".to_string()
                };
                env_card = env_card.child(
                    div().flex().items_center().gap(px(12.0)).px(px(12.0)).py(px(6.0)).border_b_1().border_color(theme.border_subtle).font_family(crate::theme::MONO_FONT).text_size(px(11.5))
                        .child(div().w(px(220.0)).flex_shrink_0().text_color(theme.brand_400).overflow_hidden().text_ellipsis().child(k.to_string()))
                        .child(div().flex_1().min_w_0().text_color(theme.text_muted).overflow_hidden().text_ellipsis().child(val)),
                );
            }
            scroll = scroll.child(env_card);
        }

        // Volume Mounts
        if let Some(mounts) = c.get("volumeMounts").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
            let mut m_card = card_container(theme).flex().flex_col().overflow_hidden().child(
                div().px(px(12.0)).py(px(8.0)).border_b_1().border_color(theme.border_card)
                    .child(section_title(&format!("Volume Mounts ({})", mounts.len()), theme)),
            );
            for m in mounts {
                let vn = m.get("name").and_then(|v| v.as_str()).unwrap_or("-");
                let mp = m.get("mountPath").and_then(|v| v.as_str()).unwrap_or("-");
                let ro = m.get("readOnly").and_then(|v| v.as_bool()).unwrap_or(false);
                m_card = m_card.child(
                    div().flex().items_center().gap(px(12.0)).px(px(12.0)).py(px(6.0)).border_b_1().border_color(theme.border_subtle).font_family(crate::theme::MONO_FONT).text_size(px(11.5))
                        .child(div().w(px(200.0)).flex_shrink_0().text_color(theme.text_default).overflow_hidden().text_ellipsis().child(vn.to_string()))
                        .child(div().flex_1().min_w_0().text_color(theme.text_muted).overflow_hidden().text_ellipsis().child(mp.to_string()))
                        .when(ro, |el| el.child(chip("RO", theme))),
                );
            }
            scroll = scroll.child(m_card);
        }

        div()
            .id("det-container-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(scroll)
    }

    /// Aptakube-exact Node Overview layout
    fn render_node_overview(
        &mut self,
        item: &ResourceItem,
        raw: &Value,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut scroll = div()
            .id("det-overview-scroll")
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(22.0));

        // 1. Collapsible 2-column Labels & Annotations box
        let labels_vec: Vec<(String, String)> = item.labels.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let annos_vec: Vec<(String, String)> = item.annotations.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let l_limit = if self.show_all_labels { labels_vec.len() } else { 3.min(labels_vec.len()) };
        let a_limit = if self.show_all_annotations { annos_vec.len() } else { 3.min(annos_vec.len()) };
        let l_extra = labels_vec.len().saturating_sub(l_limit);
        let a_extra = annos_vec.len().saturating_sub(a_limit);

        let labels_box = div()
            .w_full()
            .flex_shrink_0()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border_default)
            .bg(theme.bg_default)
            .p(px(10.0))
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(
                div()
                    .id("node-meta-collapse")
                    .size(px(20.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(theme.bg_hover))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .flex_shrink_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.labels_collapsed = !this.labels_collapsed;
                        cx.notify();
                    }))
                    .child(icon_svg(
                        if self.labels_collapsed { "icons/chevron-right.svg" } else { "icons/chevron-down.svg" },
                        12.0,
                        theme.icon_muted,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .when(self.labels_collapsed, |el| {
                        el.items_center()
                            .gap(px(14.0))
                            .text_size(px(12.0))
                            .text_color(theme.text_subtle)
                            .child(format!("Labels ({})", labels_vec.len()))
                            .child(format!("Annotations ({})", annos_vec.len()))
                    })
                    .when(!self.labels_collapsed, |el| {
                        let mut l_col = div()
                            .flex_1()
                            .min_w_0()
                            .pr(px(12.0))
                            .border_r_1()
                            .border_color(theme.border_subtle)
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).pb(px(2.0)).child("Labels"));
                        if labels_vec.is_empty() {
                            l_col = l_col.child(div().text_size(px(12.0)).text_color(theme.text_placeholder).child("-"));
                        } else {
                            for (k, v) in labels_vec.iter().take(l_limit) {
                                l_col = l_col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(12.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(div().text_color(theme.text_default).child(format!("{k}:")))
                                        .child(div().text_color(theme.text_subtle).overflow_hidden().text_ellipsis().child(v.clone())),
                                );
                            }
                            if l_extra > 0 || (self.show_all_labels && labels_vec.len() > 3) {
                                l_col = l_col.child(
                                    div()
                                        .id("node-labels-more")
                                        .pt(px(2.0))
                                        .text_size(px(11.5))
                                        .text_color(theme.text_subtle)
                                        .hover(|s| s.text_color(theme.text_default))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_all_labels = !this.show_all_labels;
                                            cx.notify();
                                        }))
                                        .child(if self.show_all_labels {
                                            "Show less".to_string()
                                        } else {
                                            format!("+{l_extra} more")
                                        }),
                                );
                            }
                        }

                        let mut a_col = div()
                            .flex_1()
                            .min_w_0()
                            .pl(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).pb(px(2.0)).child("Annotations"));
                        if annos_vec.is_empty() {
                            a_col = a_col.child(div().text_size(px(12.0)).text_color(theme.text_placeholder).child("-"));
                        } else {
                            for (k, v) in annos_vec.iter().take(a_limit) {
                                a_col = a_col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(12.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(div().text_color(theme.text_default).child(format!("{k}:")))
                                        .child(div().text_color(theme.text_subtle).overflow_hidden().text_ellipsis().child(v.clone())),
                                );
                            }
                            if a_extra > 0 || (self.show_all_annotations && annos_vec.len() > 3) {
                                a_col = a_col.child(
                                    div()
                                        .id("node-annos-more")
                                        .pt(px(2.0))
                                        .text_size(px(11.5))
                                        .text_color(theme.text_subtle)
                                        .hover(|s| s.text_color(theme.text_default))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_all_annotations = !this.show_all_annotations;
                                            cx.notify();
                                        }))
                                        .child(if self.show_all_annotations {
                                            "Show less".to_string()
                                        } else {
                                            format!("+{a_extra} more")
                                        }),
                                );
                            }
                        }

                        el.child(l_col).child(a_col)
                    }),
            );
        scroll = scroll.child(labels_box);

        // 2. 4-Column Borderless Node Info Grid
        let info = raw.pointer("/status/nodeInfo");
        let os_img = info.and_then(|i| i.get("osImage")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
        let os_name = info.and_then(|i| i.get("operatingSystem")).and_then(|v| v.as_str()).unwrap_or("");
        let arch = info.and_then(|i| i.get("architecture")).and_then(|v| v.as_str()).unwrap_or("");
        let os_arch = if !os_name.is_empty() && !arch.is_empty() {
            format!("{os_name}/{arch}")
        } else {
            String::new()
        };
        let kernel = info.and_then(|i| i.get("kernelVersion")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
        let kubelet = info.and_then(|i| i.get("kubeletVersion")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
        let kube_proxy = info.and_then(|i| i.get("kubeProxyVersion")).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("-").to_string();

        let addr_of = |t: &str| -> String {
            raw.pointer("/status/addresses")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.iter().find(|a| a.get("type").and_then(|v| v.as_str()) == Some(t)))
                .and_then(|a| a.get("address").and_then(|v| v.as_str()))
                .unwrap_or("-")
                .to_string()
        };
        let hostname = addr_of("Hostname");
        let internal_ip = addr_of("InternalIP");
        let external_ip = addr_of("ExternalIP");

        let roles: Vec<String> = item
            .labels
            .keys()
            .filter_map(|k| k.strip_prefix("node-role.kubernetes.io/"))
            .filter(|r| !r.is_empty())
            .map(String::from)
            .collect();
        let roles_str = if roles.is_empty() { "-".to_string() } else { roles.join(", ") };

        let taints: Vec<String> = raw
            .pointer("/spec/taints")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|t| {
                        let k = t.get("key").and_then(|v| v.as_str()).unwrap_or("");
                        let val = t.get("value").and_then(|v| v.as_str()).unwrap_or("");
                        let eff = t.get("effect").and_then(|v| v.as_str()).unwrap_or("");
                        if val.is_empty() {
                            format!("{k}:{eff}")
                        } else {
                            format!("{k}={val}:{eff}")
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let unsched = raw.pointer("/spec/unschedulable").and_then(|v| v.as_bool()).unwrap_or(false);
        let is_ready = raw
            .pointer("/status/conditions")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.iter().find(|c| c.get("type").and_then(|v| v.as_str()) == Some("Ready")))
            .and_then(|c| c.get("status").and_then(|v| v.as_str()))
            == Some("True");

        let active_conditions: Vec<(String, bool)> = raw
            .pointer("/status/conditions")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| {
                        let ct = c.get("type")?.as_str()?;
                        let st = c.get("status")?.as_str()?;
                        if st == "True" {
                            Some((ct.to_string(), ct != "Ready"))
                        } else {
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        let info_grid = div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .px(px(2.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(16.0))
                    .child(
                        div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Status"))
                            .child(
                                div().flex().items_center().gap(px(6.0))
                                    .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(if is_ready { theme.success_text } else { theme.danger_text }).child(if is_ready { "Ready" } else { "NotReady" }))
                                    .when(unsched, |el| el.child(div().text_size(px(12.0)).text_color(theme.warning_text).child("Unschedulable"))),
                            ),
                    )
                    .child(
                        div().flex_1().min_w_0().flex().flex_col().gap(px(3.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("OS Image"))
                            .child(div().text_size(px(13.0)).text_color(theme.text_default).child(os_img))
                            .when(!os_arch.is_empty(), |el| {
                                el.child(div().text_size(px(12.5)).text_color(theme.text_default).child(os_arch))
                            }),
                    )
                    .child(node_grid_field("Kernel", kernel, theme))
                    .child(node_grid_field("Kubelet Version", kubelet, theme)),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(16.0))
                    .child(node_grid_field("Kube-proxy Version", kube_proxy, theme))
                    .child(node_grid_field("Hostname", hostname, theme))
                    .child(node_grid_field("Internal IP", internal_ip, theme))
                    .child(node_grid_field("External IP", external_ip, theme)),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(16.0))
                    .child(node_grid_field("Roles", roles_str, theme))
                    .child(
                        div().flex_grow(3.0).flex_basis(px(0.0)).min_w_0().flex().flex_col().gap(px(3.0))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Taints"))
                            .child(if taints.is_empty() {
                                div().text_size(px(13.0)).text_color(theme.text_subtle).child("-").into_any_element()
                            } else {
                                div().flex().flex_wrap().gap(px(5.0)).children(taints.into_iter().map(|t| chip(t, theme))).into_any_element()
                            }),
                    ),
            )
            .child(
                div().flex().flex_col().gap(px(4.0))
                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Conditions"))
                    .child(if active_conditions.is_empty() {
                        div().text_size(px(13.0)).text_color(theme.text_subtle).child("-").into_any_element()
                    } else {
                        div().flex().flex_wrap().gap(px(8.0)).children(active_conditions.into_iter().map(|(ct, is_warn)| {
                            div()
                                .text_size(px(13.0))
                                .text_color(if is_warn { theme.warning_text } else { theme.text_default })
                                .child(ct)
                        })).into_any_element()
                    }),
            );
        scroll = scroll.child(info_grid.w_full().flex_shrink_0());

        // 3. Utilization Section (CPU + Memory side-by-side cards)
        let cpu_alloc_m = raw.pointer("/status/allocatable/cpu").and_then(|v| v.as_str()).and_then(parse_cpu_millicores).unwrap_or(0.0);
        let mem_alloc_b = raw.pointer("/status/allocatable/memory").and_then(|v| v.as_str()).and_then(parse_memory_bytes).unwrap_or(0);
        let pods_alloc: usize = raw.pointer("/status/allocatable/pods").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()).unwrap_or(110);

        let cpu_req_sum: f64 = self.related_pods.iter().map(|p| p.cpu_req_m.unwrap_or(0.0)).sum();
        let cpu_lim_sum: f64 = self.related_pods.iter().map(|p| p.cpu_lim_m.unwrap_or(0.0)).sum();
        let mem_req_sum: u64 = self.related_pods.iter().map(|p| p.mem_req_bytes.unwrap_or(0)).sum();
        let mem_lim_sum: u64 = self.related_pods.iter().map(|p| p.mem_lim_bytes.unwrap_or(0)).sum();

        let cpu_usage_ratio = match self.node_cpu_usage_m {
            Some(u) if cpu_alloc_m > 0.0 => (u / cpu_alloc_m) as f32,
            _ => 0.0,
        };
        let mem_usage_ratio = match self.node_mem_usage_bytes {
            Some(u) if mem_alloc_b > 0 => (u as f64 / mem_alloc_b as f64) as f32,
            _ => 0.0,
        };

        let cpu_card = render_utilization_card(
            "CPU",
            "icons/cpu.svg",
            self.node_cpu_usage_m.map(format_cpu),
            format_cpu(cpu_alloc_m),
            cpu_usage_ratio,
            format_cpu(cpu_req_sum),
            if cpu_alloc_m > 0.0 { (cpu_req_sum / cpu_alloc_m) as f32 } else { 0.0 },
            format_cpu(cpu_lim_sum),
            if cpu_alloc_m > 0.0 { (cpu_lim_sum / cpu_alloc_m) as f32 } else { 0.0 },
            if cpu_usage_ratio > 0.95 { theme.danger_icon } else if cpu_usage_ratio > 0.90 { theme.warning_icon } else { theme.dataviz_cpu },
            theme,
        );
        let mem_card = render_utilization_card(
            "Memory",
            "icons/hard-drive.svg",
            self.node_mem_usage_bytes.map(format_bytes),
            format_bytes(mem_alloc_b),
            mem_usage_ratio,
            format_bytes(mem_req_sum),
            if mem_alloc_b > 0 { (mem_req_sum as f64 / mem_alloc_b as f64) as f32 } else { 0.0 },
            format_bytes(mem_lim_sum),
            if mem_alloc_b > 0 { (mem_lim_sum as f64 / mem_alloc_b as f64) as f32 } else { 0.0 },
            if mem_usage_ratio > 0.95 { theme.danger_icon } else if mem_usage_ratio > 0.90 { theme.warning_icon } else { theme.dataviz_memory },
            theme,
        );

        scroll = scroll.child(
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Utilization"))
                .child(div().flex().flex_wrap().gap(px(18.0)).child(cpu_card).child(mem_card)),
        );

        // 4. Pods Section — overflow-visible directly inside whole-page scroll (matching Aptakube Node view!)
        let pod_count = self.related_pods.len();
        let pod_ratio = if pods_alloc > 0 { (pod_count as f32 / pods_alloc as f32).clamp(0.0, 1.0) } else { 0.0 };
        let pod_pct = (pod_ratio * 100.0).round() as i64;

        let max_ns_chars = self
            .related_pods
            .iter()
            .filter_map(|p| p.namespace.as_deref().map(|s| s.len()))
            .max()
            .unwrap_or(14);
        let max_name_chars = self.related_pods.iter().map(|p| p.name.len()).max().unwrap_or(24);
        let max_owner_chars = self
            .related_pods
            .iter()
            .filter_map(|p| p.owner_refs.first().map(|o| o.name.len()))
            .max()
            .unwrap_or(16);
        let ns_col_w = ((max_ns_chars as f32) * 7.5 + 20.0).clamp(130.0, 220.0);
        let name_col_w = ((max_name_chars as f32) * 7.5 + 24.0).clamp(220.0, 380.0);
        let owner_col_w = ((max_owner_chars as f32) * 7.5 + 24.0).clamp(160.0, 280.0);
        // Aptakube Node Pods columns: Namespace, Name, Ready, Status, CPU Usage, Memory Usage, Restarts, Last Restart, Last Restart Reason, Owner, Pod IP, Age
        let node_pods_min_w = ns_col_w + name_col_w + 64.0 + 105.0 + 155.0 + 155.0 + 72.0 + 100.0 + 160.0 + owner_col_w + 115.0 + 70.0;

        let mut pods_table = div().flex().flex_col().w_full().min_w(px(node_pods_min_w));
        pods_table = pods_table.child(
            div()
                .flex()
                .items_center()
                .h(px(34.0))
                .border_b_1()
                .border_color(theme.border_default)
                .text_size(px(13.5))
                .text_color(theme.text_subtle)
                .child(div().w(px(ns_col_w)).flex_shrink_0().pr(px(8.0)).child("Namespace"))
                .child(div().flex_1().min_w(px(name_col_w)).pr(px(8.0)).child("Name ↑"))
                .child(div().w(px(64.0)).flex_shrink_0().pr(px(8.0)).child("Ready"))
                .child(div().w(px(105.0)).flex_shrink_0().pr(px(8.0)).child("Status"))
                .child(div().w(px(155.0)).flex_shrink_0().pr(px(8.0)).child("CPU Usage"))
                .child(div().w(px(155.0)).flex_shrink_0().pr(px(8.0)).child("Memory Usage"))
                .child(div().w(px(72.0)).flex_shrink_0().pr(px(8.0)).child("Restarts"))
                .child(div().w(px(100.0)).flex_shrink_0().pr(px(8.0)).child("Last Restart"))
                .child(div().w(px(160.0)).flex_shrink_0().pr(px(8.0)).child("Last Restart Reason"))
                .child(div().w(px(owner_col_w)).flex_shrink_0().pr(px(8.0)).child("Owner"))
                .child(div().w(px(115.0)).flex_shrink_0().pr(px(8.0)).child("Pod IP"))
                .child(div().w(px(70.0)).flex_shrink_0().child("Age")),
        );

        if self.related_pods.is_empty() {
            pods_table = pods_table.child(
                div()
                    .py(px(18.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_subtle)
                    .child("No active pods scheduled on this node."),
            );
        } else {
            let pod_spec = find_spec_by_kind("v1", "Pod", &[]).unwrap();
            for (i, pod) in self.related_pods.iter().enumerate() {
                let oa = on_action.clone();
                let (c, ns, nm, sp) = (pod.context.clone(), pod.namespace.clone(), pod.name.clone(), pod_spec.clone());
                let ready_cnt = pod.containers.iter().filter(|cd| cd.ready).count();
                let total_cnt = pod.containers.len();
                let ready_color = if total_cnt > 0 && ready_cnt == total_cnt {
                    theme.success_text
                } else {
                    theme.warning_text
                };
                let (_, _, status_color, _) = theme.severity_colors(pod.severity);
                let last_restart = extract_pod_last_restart(&pod.raw);
                let last_reason = extract_pod_last_restart_reason(&pod.raw);
                let pod_ip = pod.raw.pointer("/status/podIP").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let pod_age = pod.created_at.map(format_age).unwrap_or_else(|| "-".to_string());

                let owner_el = if let Some(oref) = pod.owner_refs.first() {
                    if let Some(osp) = find_spec_by_kind(&oref.api_version, &oref.kind, &[]) {
                        let oa_o = on_action.clone();
                        let (oc, ons, onm) = (pod.context.clone(), pod.namespace.clone(), oref.name.clone());
                        div()
                            .id(("node-pod-owner-lk", i))
                            .w(px(owner_col_w))
                            .flex_shrink_0()
                            .pr(px(8.0))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(theme.brand_400)
                            .hover(|s| s.underline())
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, w, cx| {
                                oa_o(DetailAction::OpenRelated { context: oc.clone(), namespace: ons.clone(), name: onm.clone(), spec: osp.clone() }, w, cx);
                            }))
                            .child(oref.name.clone())
                            .into_any_element()
                    } else {
                        div().w(px(owner_col_w)).flex_shrink_0().pr(px(8.0)).overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(theme.text_muted).child(oref.name.clone()).into_any_element()
                    }
                } else {
                    div().w(px(owner_col_w)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_subtle).child("-").into_any_element()
                };

                let cpu_cell = render_pod_metric_cell(
                    pod.cpu_usage_m.map(format_cpu_parts),
                    pod.cpu_usage_m,
                    pod.cpu_req_m,
                    pod.cpu_lim_m,
                    theme.dataviz_cpu,
                    theme,
                );
                let mem_cell = render_pod_metric_cell(
                    pod.mem_usage_bytes.map(format_bytes_parts),
                    pod.mem_usage_bytes.map(|v| v as f64),
                    pod.mem_req_bytes.map(|v| v as f64),
                    pod.mem_lim_bytes.map(|v| v as f64),
                    theme.dataviz_memory,
                    theme,
                );

                pods_table = pods_table.child(
                    div()
                        .id(("node-pod-row", i))
                        .flex()
                        .items_center()
                        .h(px(36.0))
                        .border_b_1()
                        .border_color(theme.border_default)
                        .hover(|s| s.bg(theme.bg_muted))
                        .text_size(px(14.0))
                        .child(
                            div()
                                .w(px(ns_col_w))
                                .flex_shrink_0()
                                .pr(px(8.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_color(theme.text_default)
                                .child(pod.namespace.clone().unwrap_or_default()),
                        )
                        .child(
                            div()
                                .id(("node-pod-link", i))
                                .flex_1()
                                .min_w(px(name_col_w))
                                .pr(px(8.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_color(theme.brand_400)
                                .hover(|s| s.underline())
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    oa(
                                        DetailAction::OpenRelated {
                                            context: c.clone(),
                                            namespace: ns.clone(),
                                            name: nm.clone(),
                                            spec: sp.clone(),
                                        },
                                        window,
                                        cx,
                                    );
                                }))
                                .child(pod.name.clone()),
                        )
                        .child(
                            div()
                                .w(px(64.0))
                                .flex_shrink_0()
                                .pr(px(8.0))
                                .text_color(ready_color)
                                .child(format!("{ready_cnt}/{total_cnt}")),
                        )
                        .child(
                            div()
                                .w(px(105.0))
                                .flex_shrink_0()
                                .pr(px(8.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_color(status_color)
                                .child(pod.status_text.clone()),
                        )
                        .child(div().w(px(155.0)).flex_shrink_0().pr(px(10.0)).child(cpu_cell))
                        .child(div().w(px(155.0)).flex_shrink_0().pr(px(10.0)).child(mem_cell))
                        .child(
                            div()
                                .w(px(72.0))
                                .flex_shrink_0()
                                .pr(px(8.0))
                                .text_color(if pod.restarts > 0 { theme.text_default } else { theme.text_subtle })
                                .child(pod.restarts.to_string()),
                        )
                        .child(
                            div()
                                .w(px(100.0))
                                .flex_shrink_0()
                                .pr(px(8.0))
                                .text_color(if last_restart.is_some() { theme.warning_text } else { theme.text_subtle })
                                .child(last_restart.unwrap_or_else(|| "-".to_string())),
                        )
                        .child(
                            div()
                                .w(px(160.0))
                                .flex_shrink_0()
                                .pr(px(8.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_color(theme.text_muted)
                                .child(last_reason.unwrap_or_else(|| "-".to_string())),
                        )
                        .child(owner_el)
                        .child(div().w(px(115.0)).flex_shrink_0().pr(px(8.0)).font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_muted).child(pod_ip))
                        .child(div().w(px(70.0)).flex_shrink_0().text_color(theme.text_subtle).child(pod_age)),
                );
            }
        }

        scroll = scroll.child(
            div()
                .w_full()
                .min_w(px(node_pods_min_w))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Pods"))
                        .child(div().size(px(6.5)).rounded_full().bg(theme.success_icon))
                        .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(format!("{pod_count}/{pods_alloc}")))
                        .child(
                            div()
                                .w(px(140.0))
                                .h(px(4.5))
                                .rounded_full()
                                .bg(theme.bg_muted)
                                .overflow_hidden()
                                .child(div().h_full().rounded_full().bg(theme.text_muted).w(gpui::relative(pod_ratio))),
                        )
                        .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(format!("{pod_pct}%"))),
                )
                .child(pods_table),
        );

        self.wrap_page_scroll(false, node_pods_min_w + 32.0, scroll, theme, cx)
    }

    fn render_logs(
        &mut self,
        log_prefs: &crate::preferences::LogViewerPrefs,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let log_font_size = log_prefs.font_size.clamp(10.0, 24.0);
        let log_font_family = log_prefs.effective_font_family().to_string();
        let line_h = (log_font_size * 1.52).max(17.0);

        let targets = self.available_log_targets();
        let all_pods: Vec<String> = targets.iter().map(|(p, _)| p.clone()).collect();
        let mut all_containers: Vec<(String, bool)> = Vec::new();
        for (_, ctrs) in &targets {
            for (cn, is_init) in ctrs {
                if !all_containers.iter().any(|(existing, _)| existing == cn) {
                    all_containers.push((cn.clone(), *is_init));
                }
            }
        }
        let pod_prefix = common_pod_prefix(&all_pods);
        let show_pod_col = all_pods.len() > 1;
        let show_ctr_col = all_containers.len() > 1;

        let mut pod_color_idx: HashMap<String, usize> = HashMap::new();
        for (i, p) in all_pods.iter().enumerate() {
            pod_color_idx.insert(p.clone(), i);
        }
        let mut ctr_color_idx: HashMap<String, usize> = HashMap::new();
        for (i, (c, _)) in all_containers.iter().enumerate() {
            ctr_color_idx.insert(c.clone(), i + all_pods.len());
        }

        let compiled_search = CompiledSearch::compile(
            self.log_filter.trim(),
            self.log_regex,
            self.log_case_sensitive,
        );
        let has_query = compiled_search.is_some();
        let has_level_filter =
            self.log_format == LogFormat::Structured && self.log_enabled_levels.len() < LogLevel::ALL.len();
        let any_filter_active = has_level_filter
            || (has_query && self.log_search_mode != LogSearchMode::Find);

        let mut level_counts: HashMap<LogLevel, usize> = HashMap::new();
        for lvl in LogLevel::ALL {
            level_counts.insert(*lvl, 0);
        }
        for e in &self.log_entries {
            if let Some(lvl) = e.level() {
                let text_ok = match (&compiled_search, self.log_search_mode) {
                    (Some(s), LogSearchMode::Filter) => s.is_match(e.searchable_text(self.log_format)),
                    (Some(s), LogSearchMode::Inverse) => !s.is_match(e.searchable_text(self.log_format)),
                    _ => true,
                };
                if text_ok {
                    *level_counts.entry(lvl).or_insert(0) += 1;
                }
            }
        }

        let visible_entries: Vec<LogEntry> = self
            .log_entries
            .iter()
            .filter(|e| {
                entry_passes_filter(
                    e,
                    self.log_format,
                    &self.log_enabled_levels,
                    compiled_search.as_ref(),
                    self.log_search_mode,
                )
            })
            .cloned()
            .collect();

        let find_matches: Vec<usize> = if self.log_search_mode == LogSearchMode::Find {
            if let Some(ref s) = compiled_search {
                visible_entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| e.is_log() && s.is_match(e.searchable_text(self.log_format)))
                    .map(|(idx, _)| idx)
                    .collect()
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let active_find_match_row: Option<usize> = if find_matches.is_empty() {
            None
        } else {
            Some(find_matches[self.log_find_idx % find_matches.len()])
        };

        let visible_log_count = visible_entries.iter().filter(|e| e.is_log()).count();
        let count = visible_entries.len();

        let hist_refs: Vec<&LogEntry> = visible_entries.iter().collect();
        let hist_buckets = if self.log_show_histogram && visible_log_count >= 2 {
            build_histogram(&hist_refs, 48)
        } else {
            Vec::new()
        };

        let level_btn_label = if self.log_enabled_levels.len() == LogLevel::ALL.len() {
            "All Levels".to_string()
        } else if self.log_enabled_levels.is_empty() {
            "No Levels".to_string()
        } else if self.log_enabled_levels.len() == 1 {
            self.log_enabled_levels
                .iter()
                .next()
                .map(|l| l.label().to_string())
                .unwrap_or_default()
        } else {
            format!("{} Levels", self.log_enabled_levels.len())
        };

        let sel_pods_count = if self.log_selected_pods.is_empty() {
            all_pods.len()
        } else {
            all_pods.iter().filter(|p| self.log_selected_pods.contains(*p)).count()
        };
        let sel_ctrs_count = if self.log_selected_containers.is_empty() {
            all_containers.iter().filter(|(_, init)| !init).count().max(all_containers.len().min(1))
        } else {
            all_containers.iter().filter(|(c, _)| self.log_selected_containers.contains(c)).count()
        };
        let streams_btn_label = if all_pods.len() > 1 {
            format!("{sel_pods_count}/{} pods", all_pods.len())
        } else if all_containers.len() > 1 {
            format!("{sel_ctrs_count}/{} ctrs", all_containers.len())
        } else {
            all_containers
                .first()
                .map(|(c, _)| c.clone())
                .unwrap_or_else(|| "Container".to_string())
        };

        let search_mode_label = match self.log_search_mode {
            LogSearchMode::Find => "Find",
            LogSearchMode::Filter => "Filter",
            LogSearchMode::Inverse => "Exclude",
        };
        let fm_len = find_matches.len();
        let fm_cur = if fm_len > 0 { (self.log_find_idx % fm_len) + 1 } else { 0 };

        let oa_copy_all = on_action.clone();
        let oa_copy_row = on_action;
        let vis_for_copy = visible_entries.clone();
        let ts_mode_copy = self.log_timestamp_mode;
        let fmt_copy = self.log_format;

        // ── Aptakube Top Log Toolbar ──────────────────────────────────────────
        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(6.0))
            .bg(theme.bg_default)
            .border_b_1()
            .border_color(theme.border_default)
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        btn_ghost("log-pause-btn", theme)
                            .size(px(26.0))
                            .p_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_open_menu = None;
                                this.log_paused = !this.log_paused;
                                cx.notify();
                            }))
                            .child(icon_svg(
                                if self.log_paused { "icons/play.svg" } else { "icons/pause.svg" },
                                13.0,
                                if self.log_paused { theme.success_icon } else { theme.icon_muted },
                            )),
                    )
                    .when(self.log_format == LogFormat::Structured, |el| {
                        let is_open = self.log_open_menu == Some(LogMenu::Levels);
                        el.child(
                            div()
                                .id("log-levels-btn")
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .bg(if is_open || has_level_filter { theme.bg_muted } else { theme.transparent() })
                                .border_1()
                                .border_color(if has_level_filter { theme.brand_500 } else { theme.border_default })
                                .text_size(px(11.5))
                                .text_color(if has_level_filter { theme.brand_400 } else { theme.text_muted })
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.bg_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.log_open_menu = if this.log_open_menu == Some(LogMenu::Levels) {
                                        None
                                    } else {
                                        Some(LogMenu::Levels)
                                    };
                                    cx.notify();
                                }))
                                .child(level_btn_label.clone())
                                .child(icon_svg("icons/chevron-down.svg", 10.0, theme.icon_muted)),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .h(px(26.0))
                            .w(px(250.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .bg(theme.bg_subtle)
                            .border_1()
                            .border_color(theme.border_default)
                            .child(icon_svg("icons/search.svg", 11.5, theme.icon_muted))
                            .child(div().flex_1().min_w_0().child(self.log_filter_input.clone()))
                            .when(!self.log_filter.is_empty(), |el| {
                                el.child(
                                    div()
                                        .id("log-search-clear")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.log_filter_input.update(cx, |i, cx| i.clear(cx));
                                            this.log_filter.clear();
                                            this.log_find_idx = 0;
                                            cx.notify();
                                        }))
                                        .child(icon_svg("icons/x.svg", 10.5, theme.icon_muted)),
                                )
                            })
                            .child(
                                div()
                                    .id("log-toggle-case")
                                    .px(px(4.0))
                                    .py(px(1.5))
                                    .rounded(px(3.0))
                                    .bg(if self.log_case_sensitive { theme.brand_subtle } else { theme.transparent() })
                                    .text_size(px(10.5))
                                    .font_family(crate::theme::MONO_FONT)
                                    .text_color(if self.log_case_sensitive { theme.brand_400 } else { theme.text_subtle })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.log_case_sensitive = !this.log_case_sensitive;
                                        this.log_find_idx = 0;
                                        cx.notify();
                                    }))
                                    .child("Aa"),
                            )
                            .child(
                                div()
                                    .id("log-toggle-regex")
                                    .px(px(4.0))
                                    .py(px(1.5))
                                    .rounded(px(3.0))
                                    .bg(if self.log_regex { theme.brand_subtle } else { theme.transparent() })
                                    .text_size(px(10.5))
                                    .font_family(crate::theme::MONO_FONT)
                                    .text_color(if self.log_regex { theme.brand_400 } else { theme.text_subtle })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.log_regex = !this.log_regex;
                                        this.log_find_idx = 0;
                                        cx.notify();
                                    }))
                                    .child(".*"),
                            ),
                    )
                    .child(
                        div()
                            .id("log-search-mode")
                            .h(px(26.0))
                            .px(px(7.5))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .border_1()
                            .border_color(match self.log_search_mode {
                                LogSearchMode::Find => theme.border_default,
                                LogSearchMode::Filter => theme.brand_500,
                                LogSearchMode::Inverse => theme.danger_icon,
                            })
                            .bg(match self.log_search_mode {
                                LogSearchMode::Find => theme.bg_subtle,
                                LogSearchMode::Filter => theme.brand_subtle,
                                LogSearchMode::Inverse => theme.danger_bg_subtle,
                            })
                            .text_size(px(11.0))
                            .text_color(match self.log_search_mode {
                                LogSearchMode::Find => theme.text_muted,
                                LogSearchMode::Filter => theme.brand_400,
                                LogSearchMode::Inverse => theme.danger_text,
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_search_mode = match this.log_search_mode {
                                    LogSearchMode::Find => LogSearchMode::Filter,
                                    LogSearchMode::Filter => LogSearchMode::Inverse,
                                    LogSearchMode::Inverse => LogSearchMode::Find,
                                };
                                this.log_find_idx = 0;
                                cx.notify();
                            }))
                            .child(search_mode_label),
                    )
                    .when(has_query && self.log_search_mode == LogSearchMode::Find, |el| {
                        let fm_prev = find_matches.clone();
                        let fm_next = find_matches.clone();
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(if fm_len == 0 { theme.danger_text } else { theme.text_subtle })
                                        .child(if fm_len == 0 {
                                            "0 matches".to_string()
                                        } else {
                                            format!("{fm_cur} / {fm_len}")
                                        }),
                                )
                                .when(fm_len > 0, |e| {
                                    e.child(
                                        btn_ghost("log-find-prev", theme)
                                            .size(px(22.0))
                                            .p_0()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let len = fm_prev.len();
                                                if len > 0 {
                                                    this.log_find_idx = (this.log_find_idx + len - 1) % len;
                                                    let row_idx = fm_prev[this.log_find_idx];
                                                    if !this.log_line_wrap {
                                                        this.log_scroll.scroll_to_item(row_idx, gpui::ScrollStrategy::Center);
                                                    }
                                                    cx.notify();
                                                }
                                            }))
                                            .child("↑"),
                                    )
                                    .child(
                                        btn_ghost("log-find-next", theme)
                                            .size(px(22.0))
                                            .p_0()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let len = fm_next.len();
                                                if len > 0 {
                                                    this.log_find_idx = (this.log_find_idx + 1) % len;
                                                    let row_idx = fm_next[this.log_find_idx];
                                                    if !this.log_line_wrap {
                                                        this.log_scroll.scroll_to_item(row_idx, gpui::ScrollStrategy::Center);
                                                    }
                                                    cx.notify();
                                                }
                                            }))
                                            .child("↓"),
                                    )
                                }),
                        )
                    })
                    .when(has_query && self.log_search_mode != LogSearchMode::Find, |el| {
                        el.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(if visible_log_count == 0 { theme.danger_text } else { theme.text_subtle })
                                .child(if visible_log_count == 0 {
                                    "No Matches".to_string()
                                } else {
                                    format!("{visible_log_count} logs")
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .when(all_pods.len() > 1 || all_containers.len() > 1, |el| {
                        let is_open = self.log_open_menu == Some(LogMenu::Streams);
                        el.child(
                            div()
                                .id("log-streams-btn")
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .bg(if is_open { theme.bg_muted } else { theme.transparent() })
                                .border_1()
                                .border_color(theme.border_default)
                                .text_size(px(11.5))
                                .text_color(theme.text_muted)
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.bg_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.log_open_menu = if this.log_open_menu == Some(LogMenu::Streams) {
                                        None
                                    } else {
                                        Some(LogMenu::Streams)
                                    };
                                    cx.notify();
                                }))
                                .child(icon_svg("icons/layers.svg", 11.5, theme.icon_muted))
                                .child(streams_btn_label.clone())
                                .child(icon_svg("icons/chevron-down.svg", 10.0, theme.icon_muted)),
                        )
                    })
                    .child({
                        let is_open = self.log_open_menu == Some(LogMenu::Since);
                        let is_prev = self.log_time_range == LogTimeRange::Previous;
                        div()
                            .id("log-since-btn")
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .bg(if is_open { theme.bg_muted } else { theme.transparent() })
                            .border_1()
                            .border_color(if is_prev { theme.warning_icon } else { theme.border_default })
                            .text_size(px(11.5))
                            .text_color(if is_prev { theme.warning_text } else { theme.text_muted })
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.log_open_menu = if this.log_open_menu == Some(LogMenu::Since) {
                                    None
                                } else {
                                    Some(LogMenu::Since)
                                };
                                cx.notify();
                            }))
                            .child(self.log_time_range.short_label())
                            .child(icon_svg("icons/chevron-down.svg", 10.0, theme.icon_muted))
                    })
                    .child(
                        div()
                            .id("log-wrap-pill")
                            .h(px(26.0))
                            .px(px(7.5))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .border_1()
                            .border_color(if self.log_line_wrap { theme.brand_500 } else { theme.border_default })
                            .bg(if self.log_line_wrap { theme.brand_subtle } else { theme.transparent() })
                            .text_size(px(11.0))
                            .text_color(if self.log_line_wrap { theme.brand_400 } else { theme.text_muted })
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_line_wrap = !this.log_line_wrap;
                                cx.notify();
                            }))
                            .child("Wrap"),
                    )
                    .child(
                        btn_ghost("log-display-btn", theme)
                            .size(px(26.0))
                            .p_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.log_open_menu = if this.log_open_menu == Some(LogMenu::Display) {
                                    None
                                } else {
                                    Some(LogMenu::Display)
                                };
                                cx.notify();
                            }))
                            .child(icon_svg("icons/sliders.svg", 13.0, theme.icon_muted)),
                    )
                    .child(
                        btn_ghost("log-mark-btn", theme)
                            .h(px(26.0))
                            .px(px(6.0))
                            .text_size(px(11.0))
                            .text_color(theme.text_subtle)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let now = Utc::now();
                                this.log_entries.push(LogEntry::Mark {
                                    timestamp: now,
                                    timestamp_ms: now.timestamp_millis(),
                                });
                                cx.notify();
                            }))
                            .child("Mark"),
                    )
                    .child(
                        btn_ghost("log-copy-btn", theme)
                            .size(px(26.0))
                            .p_0()
                            .on_click(cx.listener(move |_, _, window, cx| {
                                let txt = vis_for_copy
                                    .iter()
                                    .filter_map(|e| match e {
                                        LogEntry::Log { timestamp, .. } => {
                                            let ts = format_log_timestamp(*timestamp, ts_mode_copy);
                                            let body = e.display_text(fmt_copy);
                                            if ts.is_empty() {
                                                Some(body.to_string())
                                            } else {
                                                Some(format!("{ts} {body}"))
                                            }
                                        }
                                        LogEntry::Mark { timestamp, .. } => {
                                            Some(format!("--- {} ---", format_log_timestamp(Some(*timestamp), LogTimestampMode::Utc)))
                                        }
                                        LogEntry::Notice { message, .. } => Some(format!("[notice] {message}")),
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                cx.write_to_clipboard(ClipboardItem::new_string(txt));
                                oa_copy_all(
                                    DetailAction::Toast {
                                        title: format!("Copied {} log lines", vis_for_copy.len()),
                                        message: None,
                                        is_error: false,
                                    },
                                    window,
                                    cx,
                                );
                            }))
                            .child(icon_svg("icons/copy.svg", 13.0, theme.icon_muted)),
                    )
                    .child(
                        btn_ghost("log-clear-btn", theme)
                            .size(px(26.0))
                            .p_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_entries.clear();
                                this.log_find_idx = 0;
                                cx.notify();
                            }))
                            .child(icon_svg("icons/trash.svg", 13.0, theme.icon_muted)),
                    ),
            );

        // ── Interactive Log Volume Histogram (Aptakube `jk`) ──────────────────
        let max_bucket = hist_buckets.iter().map(|b| b.total).max().unwrap_or(1).max(1) as f32;
        let histogram_el = if hist_buckets.is_empty() {
            None
        } else {
            let mut bars = div()
                .flex()
                .items_end()
                .gap(px(2.0))
                .h(px(34.0))
                .px(px(10.0))
                .py(px(4.0))
                .bg(theme.bg_default)
                .border_b_1()
                .border_color(theme.border_subtle)
                .flex_shrink_0();
            for (bi, b) in hist_buckets.iter().enumerate() {
                let total_h = if b.total == 0 {
                    2.0
                } else {
                    ((b.total as f32 / max_bucket) * 24.0).clamp(3.0, 24.0)
                };
                let seek_idx = b.first_visible_idx;
                let mut col = div()
                    .id(("log-hist-bar", bi))
                    .flex_1()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .when(seek_idx.is_some(), |el| el.cursor_pointer())
                    .hover(|s| s.bg(theme.bg_hover));
                if let Some(target_idx) = seek_idx {
                    col = col.on_click(cx.listener(move |this, _, _, cx| {
                        if !this.log_line_wrap {
                            this.log_scroll.scroll_to_item(target_idx, gpui::ScrollStrategy::Top);
                        }
                        cx.notify();
                    }));
                }
                if b.total == 0 {
                    col = col.child(div().w_full().h(px(2.0)).rounded(px(1.0)).bg(theme.bg_muted));
                } else {
                    let denom = b.total as f32;
                    let mut stack = div()
                        .w_full()
                        .h(px(total_h))
                        .rounded_t(px(1.5))
                        .overflow_hidden()
                        .flex()
                        .flex_col();
                    if b.error > 0 {
                        stack = stack.child(
                            div()
                                .w_full()
                                .h(gpui::relative(b.error as f32 / denom))
                                .bg(theme.danger_icon),
                        );
                    }
                    if b.warn > 0 {
                        stack = stack.child(
                            div()
                                .w_full()
                                .h(gpui::relative(b.warn as f32 / denom))
                                .bg(theme.warning_icon),
                        );
                    }
                    if b.info > 0 {
                        stack = stack.child(
                            div()
                                .w_full()
                                .h(gpui::relative(b.info as f32 / denom))
                                .bg(theme.info_icon),
                        );
                    }
                    if b.other > 0 {
                        stack = stack.child(
                            div()
                                .w_full()
                                .h(gpui::relative(b.other as f32 / denom))
                                .bg(theme.border_strong),
                        );
                    }
                    col = col.child(stack);
                }
                bars = bars.child(col);
            }
            Some(bars)
        };

        // ── Popover Menus ─────────────────────────────────────────────────────
        let popover_el = match self.log_open_menu {
            Some(LogMenu::Levels) => {
                let all_sel = self.log_enabled_levels.len() == LogLevel::ALL.len();
                let mut list = div()
                    .id("log-levels-pop")
                    .absolute()
                    .top(px(38.0))
                    .left(px(42.0))
                    .w(px(200.0))
                    .p(px(6.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("log-lvl-toggle-all")
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .text_size(px(11.5))
                            .text_color(theme.brand_400)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if all_sel {
                                    this.log_enabled_levels.clear();
                                } else {
                                    this.log_enabled_levels = LogLevel::ALL.iter().copied().collect();
                                }
                                cx.notify();
                            }))
                            .child(if all_sel { "Deselect All" } else { "Select All" }),
                    )
                    .child(div().h(px(1.0)).my(px(2.0)).bg(theme.border_subtle));
                for (idx, lvl) in LogLevel::ALL.iter().copied().enumerate() {
                    let checked = self.log_enabled_levels.contains(&lvl);
                    let cnt = level_counts.get(&lvl).copied().unwrap_or(0);
                    list = list.child(
                        div()
                            .id(("log-lvl-opt", idx))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(4.5))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.log_enabled_levels.remove(&lvl) {
                                    this.log_enabled_levels.insert(lvl);
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(
                                        div()
                                            .size(px(13.0))
                                            .rounded(px(3.0))
                                            .border_1()
                                            .border_color(if checked { theme.brand_500 } else { theme.border_strong })
                                            .bg(if checked { theme.brand_600 } else { theme.transparent() })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(checked, |e| e.child(icon_svg("icons/check.svg", 9.0, theme.text_on_color))),
                                    )
                                    .child(div().size(px(7.0)).rounded_full().bg(lvl.dot_color(theme)))
                                    .child(div().text_size(px(12.0)).text_color(theme.text_default).child(lvl.label())),
                            )
                            .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child(cnt.to_string())),
                    );
                }
                Some(list)
            }
            Some(LogMenu::Streams) => {
                let mut pop = div()
                    .id("log-streams-pop")
                    .absolute()
                    .top(px(38.0))
                    .right(px(140.0))
                    .w(px(270.0))
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .p(px(8.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .on_click(|_, _, cx| cx.stop_propagation());

                if all_pods.len() > 1 {
                    pop = pop.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(4.0))
                            .child(div().text_size(px(10.5)).text_color(theme.text_subtle).child("PODS"))
                            .child(
                                div()
                                    .id("log-pods-all")
                                    .text_size(px(11.0))
                                    .text_color(theme.brand_400)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.log_selected_pods.clear();
                                        this.start_logs(cx);
                                    }))
                                    .child("All"),
                            ),
                    );
                    for (i, p) in all_pods.iter().enumerate() {
                        let checked = self.log_selected_pods.is_empty() || self.log_selected_pods.contains(p);
                        let p_clone = p.clone();
                        let all_p_clone = all_pods.clone();
                        let col_dot = stream_color(i);
                        pop = pop.child(
                            div()
                                .id(("log-pod-pick", i))
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .px(px(6.0))
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.bg_hover))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.log_selected_pods.is_empty() {
                                        for ap in &all_p_clone {
                                            if ap != &p_clone {
                                                this.log_selected_pods.insert(ap.clone());
                                            }
                                        }
                                    } else if !this.log_selected_pods.remove(&p_clone) {
                                        this.log_selected_pods.insert(p_clone.clone());
                                    }
                                    if this.log_selected_pods.len() == all_p_clone.len() {
                                        this.log_selected_pods.clear();
                                    }
                                    this.start_logs(cx);
                                }))
                                .child(
                                    div()
                                        .size(px(13.0))
                                        .rounded(px(3.0))
                                        .border_1()
                                        .border_color(if checked { theme.brand_500 } else { theme.border_strong })
                                        .bg(if checked { theme.brand_600 } else { theme.transparent() })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(checked, |e| e.child(icon_svg("icons/check.svg", 9.0, theme.text_on_color))),
                                )
                                .child(div().size(px(7.0)).rounded_full().bg(col_dot))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_default)
                                        .child(p.clone()),
                                ),
                        );
                    }
                    pop = pop.child(div().h(px(1.0)).my(px(4.0)).bg(theme.border_subtle));
                }

                pop = pop.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(4.0))
                        .child(div().text_size(px(10.5)).text_color(theme.text_subtle).child("CONTAINERS"))
                        .child(
                            div()
                                .id("log-ctrs-all")
                                .text_size(px(11.0))
                                .text_color(theme.brand_400)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.log_selected_containers.clear();
                                    this.start_logs(cx);
                                }))
                                .child("Default"),
                        ),
                );
                for (i, (cn, is_init)) in all_containers.iter().enumerate() {
                    let checked = if self.log_selected_containers.is_empty() {
                        !*is_init
                    } else {
                        self.log_selected_containers.contains(cn)
                    };
                    let cn_clone = cn.clone();
                    let all_c_clone = all_containers.clone();
                    pop = pop.child(
                        div()
                            .id(("log-ctr-pick", i))
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .px(px(6.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.log_selected_containers.is_empty() {
                                    for (ac, init) in &all_c_clone {
                                        if !*init {
                                            this.log_selected_containers.insert(ac.clone());
                                        }
                                    }
                                }
                                if !this.log_selected_containers.remove(&cn_clone) {
                                    this.log_selected_containers.insert(cn_clone.clone());
                                }
                                this.start_logs(cx);
                            }))
                            .child(
                                div()
                                    .size(px(13.0))
                                    .rounded(px(3.0))
                                    .border_1()
                                    .border_color(if checked { theme.brand_500 } else { theme.border_strong })
                                    .bg(if checked { theme.brand_600 } else { theme.transparent() })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(checked, |e| e.child(icon_svg("icons/check.svg", 9.0, theme.text_on_color))),
                            )
                            .child(div().text_size(px(12.0)).text_color(theme.text_default).child(cn.clone()))
                            .when(*is_init, |e| {
                                e.child(div().text_size(px(10.0)).text_color(theme.text_subtle).child("(init)"))
                            }),
                    );
                }
                Some(pop)
            }
            Some(LogMenu::Since) => {
                let mut grid = div().flex().flex_wrap().gap(px(2.0));
                for &(secs, lbl) in LogTimeRange::PRESETS_GRID {
                    let active = self.log_time_range == LogTimeRange::Since(secs);
                    grid = grid.child(
                        div()
                            .id(gpui::SharedString::from(format!("log-since-{secs}")))
                            .w(px(48.0))
                            .py(px(5.0))
                            .rounded(px(4.0))
                            .bg(if active { theme.bg_muted } else { theme.transparent() })
                            .text_size(px(11.5))
                            .text_color(if active { theme.text_strong } else { theme.text_muted })
                            .text_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.log_open_menu = None;
                                this.log_time_range = LogTimeRange::Since(secs);
                                this.start_logs(cx);
                            }))
                            .child(lbl),
                    );
                }
                let pop = div()
                    .id("log-since-pop")
                    .absolute()
                    .top(px(38.0))
                    .right(px(95.0))
                    .w(px(164.0))
                    .p(px(5.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("log-since-tail")
                            .py(px(5.0))
                            .rounded(px(4.0))
                            .bg(if self.log_time_range == LogTimeRange::Tail { theme.bg_muted } else { theme.transparent() })
                            .text_size(px(12.0))
                            .text_color(theme.text_default)
                            .text_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_open_menu = None;
                                this.log_time_range = LogTimeRange::Tail;
                                this.start_logs(cx);
                            }))
                            .child("Live Tail (500)"),
                    )
                    .child(div().h(px(1.0)).bg(theme.border_subtle))
                    .child(grid)
                    .child(div().h(px(1.0)).bg(theme.border_subtle))
                    .child(
                        div()
                            .id("log-since-all")
                            .py(px(5.0))
                            .rounded(px(4.0))
                            .bg(if self.log_time_range == LogTimeRange::All { theme.bg_muted } else { theme.transparent() })
                            .text_size(px(12.0))
                            .text_color(theme.text_default)
                            .text_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_open_menu = None;
                                this.log_time_range = LogTimeRange::All;
                                this.start_logs(cx);
                            }))
                            .child("All Logs"),
                    )
                    .child(div().h(px(1.0)).bg(theme.border_subtle))
                    .child(
                        div()
                            .id("log-since-prev")
                            .py(px(5.0))
                            .rounded(px(4.0))
                            .bg(if self.log_time_range == LogTimeRange::Previous { theme.bg_muted } else { theme.transparent() })
                            .text_size(px(12.0))
                            .text_color(if self.log_time_range == LogTimeRange::Previous { theme.warning_text } else { theme.text_default })
                            .text_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.bg_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_open_menu = None;
                                this.log_time_range = LogTimeRange::Previous;
                                this.start_logs(cx);
                            }))
                            .child("Previous"),
                    );
                Some(pop)
            }
            Some(LogMenu::Display) => {
                let pop = div()
                    .id("log-display-pop")
                    .absolute()
                    .top(px(38.0))
                    .right(px(52.0))
                    .w(px(230.0))
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_elevated)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id("log-opt-wrap")
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px(px(6.0))
                                    .py(px(4.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.bg_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.log_line_wrap = !this.log_line_wrap;
                                        cx.notify();
                                    }))
                                    .child(div().text_size(px(12.0)).text_color(theme.text_default).child("Line Wrap"))
                                    .child(
                                        div()
                                            .size(px(14.0))
                                            .rounded(px(3.0))
                                            .border_1()
                                            .border_color(if self.log_line_wrap { theme.brand_500 } else { theme.border_strong })
                                            .bg(if self.log_line_wrap { theme.brand_600 } else { theme.transparent() })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(self.log_line_wrap, |e| e.child(icon_svg("icons/check.svg", 9.5, theme.text_on_color))),
                                    ),
                            )
                            .child(
                                div()
                                    .id("log-opt-hist")
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px(px(6.0))
                                    .py(px(4.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.bg_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.log_show_histogram = !this.log_show_histogram;
                                        cx.notify();
                                    }))
                                    .child(div().text_size(px(12.0)).text_color(theme.text_default).child("Histogram"))
                                    .child(
                                        div()
                                            .size(px(14.0))
                                            .rounded(px(3.0))
                                            .border_1()
                                            .border_color(if self.log_show_histogram { theme.brand_500 } else { theme.border_strong })
                                            .bg(if self.log_show_histogram { theme.brand_600 } else { theme.transparent() })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(self.log_show_histogram, |e| e.child(icon_svg("icons/check.svg", 9.5, theme.text_on_color))),
                                    ),
                            ),
                    )
                    .child(div().h(px(1.0)).bg(theme.border_subtle))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Format"))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .id("log-fmt-struct")
                                            .flex_1()
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .border_1()
                                            .border_color(if self.log_format == LogFormat::Structured { theme.brand_500 } else { theme.border_default })
                                            .bg(if self.log_format == LogFormat::Structured { theme.brand_subtle } else { theme.bg_subtle })
                                            .text_size(px(11.5))
                                            .text_color(if self.log_format == LogFormat::Structured { theme.brand_400 } else { theme.text_muted })
                                            .text_center()
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.log_format = LogFormat::Structured;
                                                cx.notify();
                                            }))
                                            .child("Structured"),
                                    )
                                    .child(
                                        div()
                                            .id("log-fmt-raw")
                                            .flex_1()
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .border_1()
                                            .border_color(if self.log_format == LogFormat::Raw { theme.brand_500 } else { theme.border_default })
                                            .bg(if self.log_format == LogFormat::Raw { theme.brand_subtle } else { theme.bg_subtle })
                                            .text_size(px(11.5))
                                            .text_color(if self.log_format == LogFormat::Raw { theme.brand_400 } else { theme.text_muted })
                                            .text_center()
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.log_format = LogFormat::Raw;
                                                cx.notify();
                                            }))
                                            .child("Raw"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Timestamp"))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(4.0))
                                    .children([
                                        (LogTimestampMode::Utc, "UTC", "log-ts-utc"),
                                        (LogTimestampMode::Local, "Local", "log-ts-local"),
                                        (LogTimestampMode::Off, "Off", "log-ts-off"),
                                    ].into_iter().map(|(mode, lbl, id)| {
                                        let active = self.log_timestamp_mode == mode;
                                        div()
                                            .id(id)
                                            .flex_1()
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .border_1()
                                            .border_color(if active { theme.brand_500 } else { theme.border_default })
                                            .bg(if active { theme.brand_subtle } else { theme.bg_subtle })
                                            .text_size(px(11.5))
                                            .text_color(if active { theme.brand_400 } else { theme.text_muted })
                                            .text_center()
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.log_timestamp_mode = mode;
                                                cx.notify();
                                            }))
                                            .child(lbl)
                                    })),
                            ),
                    );
                Some(pop)
            }
            None => None,
        };

        // ── Log Viewport ──────────────────────────────────────────────────────
        let font_fam_arc: gpui::SharedString = log_font_family.into();
        let theme_copy = *theme;
        let ts_mode = self.log_timestamp_mode;
        let log_fmt = self.log_format;
        let line_wrap = self.log_line_wrap;

        let render_row = move |idx: usize,
                               entry: &LogEntry,
                               search: Option<&CompiledSearch>,
                               pod_prefix: &str,
                               pod_colors: &HashMap<String, usize>,
                               ctr_colors: &HashMap<String, usize>|
              -> gpui::Stateful<gpui::Div> {
            match entry {
                LogEntry::Mark { timestamp, .. } => {
                    let ts_str = format_log_timestamp(Some(*timestamp), LogTimestampMode::Local);
                    div()
                        .id(("log-row", idx))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(4.0))
                        .child(div().flex_1().h(px(1.0)).bg(theme_copy.border_default))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme_copy.text_subtle)
                                .child(ts_str),
                        )
                        .child(div().flex_1().h(px(1.0)).bg(theme_copy.border_default))
                }
                LogEntry::Notice { timestamp, message, .. } => {
                    let ts_str = format_log_timestamp(Some(*timestamp), ts_mode);
                    div()
                        .id(("log-row", idx))
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(2.0))
                        .font_family(font_fam_arc.clone())
                        .text_size(px(log_font_size))
                        .text_color(theme_copy.text_subtle)
                        .when(!ts_str.is_empty(), |el| {
                            el.child(div().flex_shrink_0().whitespace_nowrap().child(ts_str))
                        })
                        .child(div().flex_1().min_w_0().child(format!("[---] {message}")))
                }
                LogEntry::Log {
                    timestamp,
                    pod,
                    container,
                    level,
                    ..
                } => {
                    let is_active_match = active_find_match_row == Some(idx);
                    let ts_str = format_log_timestamp(*timestamp, ts_mode);
                    let short_pod = if !pod_prefix.is_empty() && pod.starts_with(pod_prefix) {
                        &pod[pod_prefix.len()..]
                    } else {
                        pod.as_str()
                    };
                    let pod_col = stream_color(pod_colors.get(pod).copied().unwrap_or(0));
                    let ctr_col = stream_color(ctr_colors.get(container).copied().unwrap_or(1));
                    let body_text = entry.display_text(log_fmt);
                    let default_fg = if matches!(level, LogLevel::Error | LogLevel::Fatal) {
                        theme_copy.danger_text
                    } else {
                        theme_copy.text_default
                    };

                    let body_el = if line_wrap && search.is_none() {
                        let spans = parse_ansi_line(body_text, &theme_copy);
                        if spans.len() <= 1 {
                            let fg = spans.first().and_then(|s| s.color).unwrap_or(default_fg);
                            let bold = spans.first().map(|s| s.bold).unwrap_or(false);
                            let mut d = div()
                                .flex_1()
                                .min_w_0()
                                .text_color(fg);
                            if bold {
                                d = d.font_weight(gpui::FontWeight::BOLD);
                            }
                            d.child(spans.into_iter().next().map(|s| s.text).unwrap_or_default())
                        } else {
                            let mut b = div().flex_1().min_w_0().flex().flex_wrap();
                            for sp in spans {
                                let mut d = div().text_color(sp.color.unwrap_or(default_fg));
                                if sp.bold {
                                    d = d.font_weight(gpui::FontWeight::BOLD);
                                }
                                b = b.child(d.child(sp.text));
                            }
                            b
                        }
                    } else {
                        let mut b = div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .when(line_wrap, |e| e.flex_wrap())
                            .when(!line_wrap, |e| e.flex_nowrap().whitespace_nowrap());

                        if let Some(s) = search {
                            let ranges = s.match_ranges(body_text);
                            if !ranges.is_empty() {
                                let mut cursor = 0usize;
                                for (st, en) in ranges {
                                    if st > cursor {
                                        b = b.child(
                                            div().text_color(default_fg).child(body_text[cursor..st].to_string()),
                                        );
                                    }
                                    b = b.child(
                                        div()
                                            .rounded(px(2.0))
                                            .px(px(1.5))
                                            .bg(if is_active_match {
                                                theme_copy.warning_icon
                                            } else {
                                                theme_copy.warning_bg_subtle
                                            })
                                            .text_color(if is_active_match {
                                                theme_copy.bg_default
                                            } else {
                                                theme_copy.warning_text
                                            })
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(body_text[st..en].to_string()),
                                    );
                                    cursor = en;
                                }
                                if cursor < body_text.len() {
                                    b = b.child(
                                        div().text_color(default_fg).child(body_text[cursor..].to_string()),
                                    );
                                }
                            } else {
                                for sp in parse_ansi_line(body_text, &theme_copy) {
                                    let mut d = div().text_color(sp.color.unwrap_or(default_fg));
                                    if sp.bold {
                                        d = d.font_weight(gpui::FontWeight::BOLD);
                                    }
                                    b = b.child(d.child(sp.text));
                                }
                            }
                        } else {
                            for sp in parse_ansi_line(body_text, &theme_copy) {
                                let mut d = div().text_color(sp.color.unwrap_or(default_fg));
                                if sp.bold {
                                    d = d.font_weight(gpui::FontWeight::BOLD);
                                }
                                b = b.child(d.child(sp.text));
                            }
                        }
                        b
                    };

                    let badge = level.short_badge();
                    let row_text_copy = body_text.to_string();
                    let oa_r = oa_copy_row.clone();

                    div()
                        .id(("log-row", idx))
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(1.5))
                        .when(!line_wrap, |e| e.h(px(line_h)).items_center())
                        .bg(if is_active_match {
                            theme_copy.bg_selected
                        } else {
                            theme_copy.transparent()
                        })
                        .hover(|s| s.bg(theme_copy.bg_hover))
                        .font_family(font_fam_arc.clone())
                        .text_size(px(log_font_size))
                        .line_height(px(line_h))
                        .cursor_pointer()
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(row_text_copy.clone()));
                            oa_r(
                                DetailAction::Toast {
                                    title: "Log line copied".into(),
                                    message: None,
                                    is_error: false,
                                },
                                window,
                                cx,
                            );
                        })
                        .when(!ts_str.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .text_color(theme_copy.text_subtle)
                                    .child(ts_str),
                            )
                        })
                        .when(show_pod_col, |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .text_color(pod_col)
                                    .child(short_pod.to_string()),
                            )
                        })
                        .when(show_ctr_col && !container.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .text_color(ctr_col)
                                    .child(container.clone()),
                            )
                        })
                        .when(log_fmt == LogFormat::Structured, |el| {
                            el.child(
                                div()
                                    .w(px(44.0))
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(level.color(&theme_copy))
                                    .child(badge),
                            )
                        })
                        .child(body_el)
                }
            }
        };

        // Compute longest unwrapped line width so horizontal scroll covers the entire longest line
        let max_line_chars = visible_entries
            .iter()
            .map(|e| {
                let extra = if ts_mode != LogTimestampMode::Off { 22 } else { 0 }
                    + if show_pod_col { 18 } else { 0 }
                    + if show_ctr_col { 14 } else { 0 }
                    + if log_fmt == LogFormat::Structured { 7 } else { 0 };
                e.display_text(log_fmt).chars().count() + extra
            })
            .max()
            .unwrap_or(80);
        let min_content_w = ((max_line_chars as f32) * (log_font_size * 0.64) + 56.0).max(520.0);

        let active_hscroll = if self.log_line_wrap {
            self.log_wrap_scroll.clone()
        } else {
            self.log_hscroll.clone()
        };
        let h_bounds = active_hscroll.bounds();
        let h_view_w = f32::from(h_bounds.size.width).max(1.0);
        let h_max_x = if f32::from(h_bounds.size.width) > 0.0 {
            f32::from(active_hscroll.max_offset().x)
        } else if !self.log_line_wrap && count > 0 {
            (min_content_w - 720.0).max(0.0)
        } else {
            0.0
        };
        let h_cur_x = (-f32::from(active_hscroll.offset().x)).clamp(0.0, h_max_x.max(0.0));
        let show_hbar = count > 0 && h_max_x > 1.0;
        let h_total_w = (h_view_w + h_max_x).max(1.0);
        let h_thumb_frac = (h_view_w / h_total_w).clamp(0.10, 1.0);
        let h_left_frac = if h_max_x > 0.0 {
            (h_cur_x / h_max_x).clamp(0.0, 1.0) * (1.0 - h_thumb_frac)
        } else {
            0.0
        };

        let log_body = if count == 0 && any_filter_active {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .bg(theme.bg_default)
                .child(div().text_size(px(16.0)).text_color(theme.text_default).child("No Matches"))
                .child(div().text_size(px(12.5)).text_color(theme.text_subtle).child("No logs found for the selected filters"))
                .child(
                    div()
                        .id("log-reset-filters")
                        .mt(px(4.0))
                        .text_size(px(12.5))
                        .text_color(theme.brand_400)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.log_enabled_levels = LogLevel::ALL.iter().copied().collect();
                            this.log_filter_input.update(cx, |i, cx| i.clear(cx));
                            this.log_filter.clear();
                            this.log_find_idx = 0;
                            cx.notify();
                        }))
                        .child("Reset Filters"),
                )
                .into_any_element()
        } else if count == 0 {
            let is_narrow = matches!(self.log_time_range, LogTimeRange::Since(_));
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .bg(theme.bg_default)
                .child(
                    div()
                        .text_size(px(15.0))
                        .text_color(theme.text_default)
                        .child(if self.log_time_range == LogTimeRange::Previous {
                            "No previous container logs"
                        } else {
                            "Waiting for logs…"
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.text_subtle)
                        .child(format!(
                            "Streaming from {} {} ({})",
                            all_pods.len(),
                            if all_pods.len() == 1 { "pod" } else { "pods" },
                            self.log_time_range.short_label()
                        )),
                )
                .when(is_narrow, |el| {
                    el.child(
                        div()
                            .id("log-expand-all")
                            .mt(px(4.0))
                            .text_size(px(12.5))
                            .text_color(theme.brand_400)
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_time_range = LogTimeRange::All;
                                this.start_logs(cx);
                            }))
                            .child("Load All Logs"),
                    )
                })
                .into_any_element()
        } else if self.log_line_wrap {
            let total = visible_entries.len();
            let start = total.saturating_sub(800);
            let ws_wheel = self.log_wrap_scroll.clone();
            let mut list = div()
                .id("pod-logs-wrap-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .max_w_full()
                .min_w_0()
                .overflow_scroll()
                .track_scroll(&self.log_wrap_scroll)
                .on_scroll(cx.listener(move |_, ev: &gpui::ScrollEvent, window, cx| {
                    if ev.modifiers.shift {
                        let delta = ev.delta.pixel_delta(window.line_height());
                        if delta.x == px(0.0) && delta.y != px(0.0) {
                            let max_ox = f32::from(ws_wheel.max_offset().x);
                            if max_ox > 0.5 {
                                let cur = ws_wheel.offset();
                                let next_x = (f32::from(cur.x) + f32::from(delta.y)).clamp(-max_ox, 0.0);
                                ws_wheel.set_offset(point(px(next_x), cur.y));
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }
                    }
                }))
                .bg(theme.bg_default)
                .py(px(6.0))
                .flex()
                .flex_col();
            if start > 0 {
                list = list.child(
                    div()
                        .px(px(10.0))
                        .py(px(4.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_subtle)
                        .child(format!("Showing latest 800 of {total} lines (disable Wrap for full virtualized scroll)")),
                );
            }
            for (offset, entry) in visible_entries[start..].iter().enumerate() {
                list = list.child(render_row(
                    start + offset,
                    entry,
                    compiled_search.as_ref(),
                    &pod_prefix,
                    &pod_color_idx,
                    &ctr_color_idx,
                ));
            }
            list.into_any_element()
        } else {
            let entries_arc = std::sync::Arc::new(visible_entries);
            let search_arc = std::sync::Arc::new(compiled_search);
            let prefix_arc = std::sync::Arc::new(pod_prefix);
            let pod_colors_arc = std::sync::Arc::new(pod_color_idx);
            let ctr_colors_arc = std::sync::Arc::new(ctr_color_idx);
            let hs_wheel = self.log_hscroll.clone();

            let ulist = uniform_list("pod-logs-uniform", count, move |range, _window, _cx| {
                let mut rows = Vec::with_capacity(range.len());
                for idx in range {
                    rows.push(render_row(
                        idx,
                        &entries_arc[idx],
                        search_arc.as_ref().as_ref(),
                        &prefix_arc,
                        &pod_colors_arc,
                        &ctr_colors_arc,
                    ));
                }
                rows
            })
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(theme.bg_default)
            .track_scroll(&self.log_scroll);

            div()
                .id("pod-logs-hscroll")
                .flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .max_w_full()
                .min_w_0()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&self.log_hscroll)
                .on_scroll(cx.listener(move |_, ev: &gpui::ScrollEvent, window, cx| {
                    if ev.modifiers.shift {
                        let delta = ev.delta.pixel_delta(window.line_height());
                        if delta.x == px(0.0) && delta.y != px(0.0) {
                            let max_ox = f32::from(hs_wheel.max_offset().x);
                            if max_ox > 0.5 {
                                let cur = f32::from(hs_wheel.offset().x);
                                let next = (cur + f32::from(delta.y)).clamp(-max_ox, 0.0);
                                hs_wheel.set_offset(point(px(next), px(0.0)));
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
                        .min_w(px(min_content_w))
                        .child(ulist),
                )
                .into_any_element()
        };

        let hs_drag_move = active_hscroll.clone();
        let hs_bar_down = active_hscroll;

        div()
            .id("log-viewer-root")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(theme.bg_default)
            .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                if let Some((start_x, start_scroll_x, max_x, track_w)) = this.log_hscroll_drag {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.log_hscroll_drag = None;
                        cx.notify();
                        return;
                    }
                    let dx = f32::from(ev.position.x) - start_x;
                    let new_x = (start_scroll_x + dx * ((track_w + max_x) / track_w.max(1.0)))
                        .clamp(0.0, max_x);
                    let cur = hs_drag_move.offset();
                    hs_drag_move.set_offset(point(px(-new_x), cur.y));
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.log_hscroll_drag.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.log_hscroll_drag.take().is_some() {
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.log_open_menu.is_some() {
                    this.log_open_menu = None;
                    cx.notify();
                }
            }))
            .child(toolbar)
            .when_some(histogram_el, |el, h| el.child(h))
            .child(log_body)
            .when(show_hbar, |el| {
                let is_dragging = self.log_hscroll_drag.is_some();
                el.child(
                    div()
                        .id("log-hbar")
                        .w_full()
                        .h(px(12.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .flex_shrink_0()
                        .border_t_1()
                        .border_color(theme.border_subtle)
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            let b = hs_bar_down.bounds();
                            let tw = f32::from(b.size.width).max(1.0);
                            let mx = f32::from(hs_bar_down.max_offset().x).max(0.0);
                            if mx <= 0.5 {
                                return;
                            }
                            let click_x = f32::from(ev.position.x);
                            let rel = ((click_x - f32::from(b.origin.x)) / tw).clamp(0.0, 1.0);
                            let cur_off = hs_bar_down.offset();
                            let cur = (-f32::from(cur_off.x)).clamp(0.0, mx);
                            let tf = (tw / (tw + mx)).clamp(0.10, 1.0);
                            let lf = (cur / mx) * (1.0 - tf);
                            let target_scroll_x = if rel >= lf && rel <= lf + tf {
                                cur
                            } else {
                                let centered = ((rel - tf * 0.5) / (1.0 - tf).max(0.001)).clamp(0.0, 1.0);
                                let nx = centered * mx;
                                hs_bar_down.set_offset(point(px(-nx), cur_off.y));
                                nx
                            };
                            this.log_hscroll_drag = Some((click_x, target_scroll_x, mx, tw));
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
            .when_some(popover_el, |el, pop| el.child(pop))
    }

    fn render_files(&mut self, theme: &ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let cur_path = self.files_path.clone();
        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(14.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex_shrink_0()
            .child(
                div().flex().items_center().gap(px(8.0))
                    .child(icon_svg("icons/folder.svg", 14.0, theme.brand_400))
                    .child(div().font_family(crate::theme::MONO_FONT).text_size(px(12.0)).text_color(theme.text_default).child(cur_path.clone())),
            )
            .child(
                div().flex().gap(px(6.0))
                    .when(cur_path != "/", |el| {
                        el.child(
                            btn_outline("files-up", "Up", theme)
                                .h(px(26.0))
                                .px(px(8.0))
                                .text_size(px(12.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let parent = std::path::Path::new(&this.files_path)
                                        .parent()
                                        .map(|p| p.to_string_lossy().to_string())
                                        .unwrap_or_else(|| "/".to_string());
                                    let target = if parent.is_empty() { "/".to_string() } else { parent };
                                    this.load_files(target, cx);
                                })),
                        )
                    })
                    .child(
                        btn_ghost("files-refresh", theme)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let p = this.files_path.clone();
                                this.load_files(p, cx);
                            }))
                            .child(icon_svg("icons/refresh.svg", 12.0, theme.icon_default)),
                    ),
            );

        let mut list_col = div()
            .id("pod-files-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(10.0));

        if let Some(ref err) = self.files_error {
            list_col = list_col.child(div().p(px(10.0)).text_size(px(12.0)).text_color(theme.danger_text).child(err.clone()));
        } else {
            for (i, entry) in self.files_entries.iter().enumerate() {
                let name = entry.name.clone();
                let is_dir = entry.is_dir;
                let base = if self.files_path.ends_with('/') {
                    self.files_path.clone()
                } else {
                    format!("{}/", self.files_path)
                };
                let full_path = if name == ".." {
                    std::path::Path::new(&self.files_path)
                        .parent()
                        .map(|p| p.to_string_lossy().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "/".to_string())
                } else {
                    format!("{base}{name}")
                };

                list_col = list_col.child(
                    div()
                        .id(("file-entry", i))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(5.0))
                        .hover(|s| s.bg(theme.bg_hover))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if is_dir {
                                this.load_files(full_path.clone(), cx);
                            } else {
                                this.preview_file(full_path.clone(), name.clone(), cx);
                            }
                        }))
                        .child(
                            div().flex().items_center().gap(px(8.0))
                                .child(icon_svg(
                                    if entry.is_dir { "icons/folder.svg" } else { "icons/file-text.svg" },
                                    13.0,
                                    if entry.is_dir { theme.brand_400 } else { theme.icon_muted },
                                ))
                                .child(div().font_family(crate::theme::MONO_FONT).text_size(px(12.0)).text_color(theme.text_default).child(entry.name.clone())),
                        )
                        .child(
                            div().flex().gap(px(14.0)).font_family(crate::theme::MONO_FONT).text_size(px(11.0)).text_color(theme.text_subtle)
                                .child(entry.size.clone())
                                .child(entry.modified.clone()),
                        ),
                );
            }
        }

        let preview = self.files_preview_content.clone().map(|content| {
            div()
                .id("file-preview")
                .w(px(420.0))
                .border_l_1()
                .border_color(theme.border_subtle)
                .bg(theme.bg_subtle)
                .p(px(12.0))
                .overflow_y_scroll()
                .font_family(crate::theme::MONO_FONT)
                .text_size(px(11.5))
                .text_color(theme.text_muted)
                .child(
                    div().pb(px(8.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong)
                        .child(self.files_preview_name.clone().unwrap_or_default()),
                )
                .child(content)
        });

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(toolbar)
            .child(div().flex().flex_1().min_h_0().child(list_col).when_some(preview, |el, p| el.child(p)))
    }

    fn render_yaml(
        &mut self,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let oa_save = on_action.clone();
        let oa_copy = on_action.clone();
        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(14.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex_shrink_0()
            .child(
                div().flex().items_center().gap(px(8.0))
                    .child(
                        btn_outline("yaml-mf", if self.show_managed_fields { "Hide managedFields" } else { "Show managedFields" }, theme)
                            .h(px(28.0))
                            .px(px(10.0))
                            .text_size(px(12.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_managed_fields = !this.show_managed_fields;
                                this.sync_yaml_editor(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        btn_ghost("yaml-copy", theme)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let txt = this.yaml_editor.read(cx).value();
                                cx.write_to_clipboard(ClipboardItem::new_string(txt));
                                oa_copy(DetailAction::Toast { title: "YAML copied".into(), message: None, is_error: false }, window, cx);
                            }))
                            .child(icon_svg("icons/copy.svg", 12.0, theme.icon_default))
                            .child("Copy"),
                    ),
            )
            .child(
                div().flex().items_center().gap(px(6.0))
                    .when(!self.yaml_editing && !self.spec.is_helm_virtual, |el| {
                        el.child(
                            btn_outline("yaml-edit", "Edit", theme)
                                .h(px(28.0))
                                .px(px(10.0))
                                .text_size(px(12.5))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.yaml_editing = true;
                                    this.yaml_error = None;
                                    this.yaml_editor.update(cx, |e, cx| {
                                        e.read_only = false;
                                        cx.notify();
                                    });
                                    cx.notify();
                                })),
                        )
                    })
                    .when(self.yaml_editing, |el| {
                        el.child(
                            btn_ghost("yaml-cancel", theme)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.yaml_editing = false;
                                    this.yaml_error = None;
                                    this.yaml_editor.update(cx, |e, cx| {
                                        e.read_only = true;
                                        cx.notify();
                                    });
                                    this.sync_yaml_editor(cx);
                                    cx.notify();
                                }))
                                .child("Cancel"),
                        )
                        .child(
                            btn_primary("yaml-apply", "Save & Apply", theme)
                                .h(px(28.0))
                                .px(px(10.0))
                                .text_size(px(12.5))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.yaml_error = None;
                                    let yaml = this.yaml_editor.read(cx).value();
                                    let pool = this.pool.clone();
                                    let ctx = this.context.clone();
                                    let oa = oa_save.clone();
                                    let (tx, rx) = async_channel::bounded(1);
                                    runtime::spawn(async move {
                                        let _ = tx.send(apply_yaml(&pool, &ctx, &yaml).await).await;
                                    });
                                    let _ = window;
                                    cx.spawn(async move |this, cx| {
                                        if let Ok(res) = rx.recv().await {
                                            let _ = this.update(cx, |this, cx| {
                                                match res {
                                                    Ok(_) => {
                                                        this.yaml_editing = false;
                                                        this.yaml_error = None;
                                                        this.yaml_editor.update(cx, |e, _cx| e.read_only = true);
                                                        this.refresh(cx);
                                                    }
                                                    Err(e) => {
                                                        this.yaml_error = Some(format!("Apply failed: {e}"));
                                                    }
                                                }
                                                cx.notify();
                                            });
                                        }
                                    })
                                    .detach();
                                    oa(DetailAction::Toast { title: "Applying YAML…".into(), message: None, is_error: false }, window, cx);
                                })),
                        )
                    }),
            );

        let yaml_err = self.yaml_error.clone();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(toolbar)
            .when_some(yaml_err, |el, err| {
                el.child(
                    div()
                        .mx(px(12.0))
                        .mt(px(8.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .bg(theme.danger_bg_subtle)
                        .border_1()
                        .border_color(theme.danger_border_subtle)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(div().text_size(px(12.0)).text_color(theme.danger_text).child(err))
                        .child(
                            btn_ghost("yaml-err-dismiss", theme)
                                .px(px(4.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.yaml_error = None;
                                    cx.notify();
                                }))
                                .child(icon_svg("icons/x.svg", 12.0, theme.danger_icon)),
                        ),
                )
            })
            .child(div().flex_1().min_h_0().p(px(12.0)).child(self.yaml_editor.clone()))
    }

    fn render_events(&self, theme: &ThemePalette) -> impl IntoElement {
        let mut scroll = div()
            .id("det-events-scroll")
            .size_full()
            .overflow_scroll()
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.0));

        if self.events.is_empty() {
            return scroll.child(empty_state(
                "icons/activity.svg",
                "No events found",
                "No Kubernetes events are recorded for this resource.",
                theme,
            ));
        }

        let mut table = div().flex().flex_col().flex_shrink_0().w_full().min_w(px(780.0));
        table = table.child(
            div()
                .flex()
                .items_center()
                .h(px(32.0))
                .border_b_1()
                .border_color(theme.border_default)
                .text_size(px(12.0))
                .text_color(theme.text_subtle)
                .child(div().w(px(86.0)).flex_shrink_0().pr(px(8.0)).child("Type"))
                .child(div().w(px(150.0)).flex_shrink_0().pr(px(8.0)).child("Reason"))
                .child(div().flex_1().min_w(px(360.0)).pr(px(8.0)).child("Message"))
                .child(div().w(px(64.0)).flex_shrink_0().pr(px(8.0)).text_right().child("Count"))
                .child(div().w(px(80.0)).flex_shrink_0().text_right().child("Last Seen")),
        );
        for (i, ev) in self.events.iter().enumerate() {
            let reason = ev.columns.get(2).cloned().unwrap_or_default();
            let msg = ev.columns.get(3).cloned().unwrap_or_default();
            let count = ev.columns.get(5).cloned().unwrap_or_default();
            let age = ev.columns.get(6).cloned().unwrap_or_default();
            let (_, _, t_color, _) = theme.severity_colors(ev.severity);
            table = table.child(
                div()
                    .id(("det-ev", i))
                    .flex()
                    .items_start()
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .hover(|s| s.bg(theme.bg_hover))
                    .text_size(px(12.5))
                    .child(div().w(px(86.0)).flex_shrink_0().pr(px(8.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(t_color).child(ev.status_text.clone()))
                    .child(div().w(px(150.0)).flex_shrink_0().pr(px(8.0)).text_color(theme.text_default).child(reason))
                    .child(div().flex_1().min_w(px(360.0)).pr(px(8.0)).text_color(theme.text_muted).child(msg))
                    .child(div().w(px(64.0)).flex_shrink_0().pr(px(8.0)).text_right().font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_subtle).child(count))
                    .child(div().w(px(80.0)).flex_shrink_0().text_right().font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_subtle).child(age)),
            );
        }
        scroll = scroll.child(table);
        scroll
    }
}

fn format_duration_secs(secs: i64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else if secs < 86400 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}d {}h", secs / 86400, (secs % 86400) / 3600)
    }
}

fn section_title(title: &str, theme: &ThemePalette) -> gpui::Div {
    div()
        .text_size(px(14.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text_default)
        .child(title.to_string())
}

fn meta_field(label: &str, value: String, mono: bool, theme: &ThemePalette) -> gpui::Div {
    let mut v = div().text_size(px(14.0)).text_color(theme.text_default);
    if mono {
        v = v.font_family(crate::theme::MONO_FONT).text_size(px(13.0));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child(label.to_string()))
        .child(v.child(value))
}

fn node_grid_field(label: &str, value: String, theme: &ThemePalette) -> gpui::Div {
    let is_empty = value == "-";
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child(label.to_string()))
        .child(
            div()
                .text_size(px(14.0))
                .text_color(if is_empty { theme.text_subtle } else { theme.text_default })
                .overflow_hidden()
                .text_ellipsis()
                .child(value),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_utilization_card(
    title: &'static str,
    icon: &'static str,
    usage_str: Option<String>,
    alloc_str: String,
    usage_ratio: f32,
    req_str: String,
    req_ratio: f32,
    lim_str: String,
    lim_ratio: f32,
    bar_color: gpui::Hsla,
    theme: &ThemePalette,
) -> gpui::Div {
    let usage_pct = (usage_ratio.clamp(0.0, 9.99) * 100.0).round() as i64;
    let clamped_u = usage_ratio.clamp(0.0, 1.0);
    let clamped_r = req_ratio.clamp(0.0, 1.0);
    let clamped_l = lim_ratio.clamp(0.0, 1.0);

    div()
        .w(px(312.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(icon_svg(icon, 14.0, bar_color))
                .child(div().text_size(px(12.5)).text_color(theme.text_subtle).child(title)),
        )
        .child(
            div()
                .p(px(10.0))
                .rounded(px(6.0))
                .bg(theme.bg_card)
                .border_1()
                .border_color(theme.border_default)
                .flex()
                .flex_col()
                .gap(px(8.0))
                // Usage header row
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .justify_between()
                        .child(div().text_size(px(12.0)).text_color(theme.text_default).child("Usage"))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme.text_strong)
                                        .child(usage_str.clone().unwrap_or_else(|| "–".to_string())),
                                )
                                .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child(format!("/ {alloc_str}"))),
                        ),
                )
                // Usage bar + pct
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .h(px(7.0))
                                .rounded(px(2.5))
                                .bg(theme.bg_muted)
                                .overflow_hidden()
                                .child(div().h_full().rounded(px(2.5)).bg(bar_color).w(gpui::relative(clamped_u))),
                        )
                        .child(
                            div()
                                .w(px(32.0))
                                .text_right()
                                .text_size(px(12.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text_default)
                                .child(if usage_str.is_some() { format!("{usage_pct}%") } else { "–".to_string() }),
                        ),
                )
                .child(div().h(px(1.0)).my(px(2.0)).bg(theme.border_subtle))
                // Allocatable row
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.0))
                        .child(div().text_color(theme.text_subtle).child("Allocatable"))
                        .child(div().text_color(theme.text_subtle).child(alloc_str)),
                )
                // Requests row
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .child(div().w(px(62.0)).text_color(theme.text_muted).child("Requests"))
                        .child(
                            div()
                                .flex_1()
                                .h(px(4.0))
                                .rounded_full()
                                .bg(theme.bg_muted)
                                .overflow_hidden()
                                .child(div().h_full().rounded_full().bg(theme.text_default).w(gpui::relative(clamped_r))),
                        )
                        .child(div().w(px(54.0)).text_right().text_color(theme.text_default).child(req_str)),
                )
                // Limits row
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .child(div().w(px(62.0)).text_color(theme.text_muted).child("Limits"))
                        .child(
                            div()
                                .flex_1()
                                .h(px(4.0))
                                .rounded_full()
                                .bg(theme.bg_muted)
                                .overflow_hidden()
                                .child(div().h_full().rounded_full().bg(theme.text_default).w(gpui::relative(clamped_l))),
                        )
                        .child(div().w(px(54.0)).text_right().text_color(theme.text_default).child(lim_str)),
                ),
        )
}

fn render_pod_metric_cell(
    parts: Option<(String, &'static str)>,
    usage: Option<f64>,
    req: Option<f64>,
    lim: Option<f64>,
    default_color: gpui::Hsla,
    theme: &ThemePalette,
) -> gpui::Div {
    let Some((num, unit)) = parts else {
        return div().text_color(theme.text_subtle).child("–");
    };
    let max_val = lim
        .filter(|&l| l > 0.0)
        .unwrap_or_else(|| usage.unwrap_or(0.0).max(req.unwrap_or(0.0)) / 0.8);
    let ratio = if max_val > 0.0 {
        (usage.unwrap_or(0.0) / max_val) as f32
    } else {
        0.0
    };
    let req_ratio = req.filter(|&r| r > 0.0 && max_val > 0.0).map(|r| (r / max_val) as f32);
    let bar_color = match (usage, lim) {
        (Some(u), Some(l)) if l > 0.0 && u / l > 0.95 => theme.danger_icon,
        (Some(u), Some(l)) if l > 0.0 && u / l > 0.90 => theme.warning_icon,
        _ => default_color,
    };

    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .w(px(50.0))
                .flex_shrink_0()
                .flex()
                .items_baseline()
                .child(div().text_size(px(13.5)).text_color(theme.text_default).child(num))
                .when(!unit.is_empty(), |el| {
                    el.child(div().pl(px(1.5)).text_size(px(11.0)).text_color(theme.text_subtle).child(unit))
                }),
        )
        .when(req.is_some() || lim.is_some(), |el| {
            el.child(
                div()
                    .relative()
                    .flex_1()
                    .h(px(7.0))
                    .rounded(px(2.0))
                    .bg(theme.bg_muted)
                    .child(
                        div()
                            .h_full()
                            .rounded(px(2.0))
                            .bg(bar_color)
                            .w(gpui::relative(ratio.clamp(0.0, 1.0))),
                    )
                    .when_some(req_ratio.filter(|&rr| rr > 0.0 && rr <= 1.0), |b, rr| {
                        b.child(
                            div()
                                .absolute()
                                .top(px(-1.5))
                                .bottom(px(-1.5))
                                .left(gpui::relative(rr.clamp(0.0, 1.0)))
                                .w(px(1.5))
                                .bg(theme.icon_muted),
                        )
                    }),
            )
        })
}

fn extract_pod_last_restart(raw: &Value) -> Option<String> {
    let mut latest: Option<DateTime<Utc>> = None;
    if let Some(cs) = raw.pointer("/status/containerStatuses").and_then(|v| v.as_array()) {
        for c in cs {
            if let Some(ts) = c.pointer("/lastState/terminated/finishedAt").and_then(|v| v.as_str()) {
                if let Ok(dt) = DateTime::parse_from_rfc3339(ts) {
                    let utc = dt.with_timezone(&Utc);
                    if latest.map(|l| utc > l).unwrap_or(true) {
                        latest = Some(utc);
                    }
                }
            }
        }
    }
    latest.map(format_age)
}

fn extract_pod_last_restart_reason(raw: &Value) -> Option<String> {
    let mut latest: Option<(DateTime<Utc>, String)> = None;
    let mut fallback: Option<String> = None;
    if let Some(cs) = raw.pointer("/status/containerStatuses").and_then(|v| v.as_array()) {
        for c in cs {
            if let Some(term) = c.pointer("/lastState/terminated") {
                let reason = term.get("reason").and_then(|v| v.as_str()).unwrap_or("Unknown");
                let code = term.get("exitCode").and_then(|v| v.as_i64());
                let label = match code {
                    Some(ec) => format!("{reason} ({ec})"),
                    None => reason.to_string(),
                };
                if let Some(ts) = term.get("finishedAt").and_then(|v| v.as_str()) {
                    if let Ok(dt) = DateTime::parse_from_rfc3339(ts) {
                        let utc = dt.with_timezone(&Utc);
                        if latest.as_ref().map(|(l, _)| utc > *l).unwrap_or(true) {
                            latest = Some((utc, label));
                            continue;
                        }
                    }
                }
                if fallback.is_none() {
                    fallback = Some(label);
                }
            }
        }
    }
    latest.map(|(_, s)| s).or(fallback)
}

fn json_scalar_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => "-".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_ref_group(
    title: &'static str,
    api_version: &'static str,
    kind: &'static str,
    names: &[String],
    namespaced: bool,
    context: &str,
    namespace: Option<&str>,
    theme: &ThemePalette,
    on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<ResourceDetailView>,
) -> gpui::Div {
    let sp = find_spec_by_kind(api_version, kind, &[]);
    let mut list = div()
        .ml(px(2.0))
        .pl(px(8.0))
        .border_l_2()
        .border_color(theme.border_default)
        .flex()
        .flex_col()
        .gap(px(2.0));
    for (i, nm) in names.iter().enumerate() {
        if let Some(spec) = sp.clone() {
            let oa = on_action.clone();
            let ctx = context.to_string();
            let ns = if namespaced { namespace.map(String::from) } else { None };
            let name_c = nm.clone();
            list = list.child(
                div()
                    .id(gpui::SharedString::from(format!("pod-ref-{kind}-{i}")))
                    .text_size(px(12.0))
                    .text_color(theme.brand_400)
                    .hover(|s| s.underline())
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, w, cx| {
                        oa(
                            DetailAction::OpenRelated {
                                context: ctx.clone(),
                                namespace: ns.clone(),
                                name: name_c.clone(),
                                spec: spec.clone(),
                            },
                            w,
                            cx,
                        );
                    }))
                    .child(nm.clone()),
            );
        } else {
            list = list.child(div().text_size(px(12.0)).text_color(theme.text_default).child(nm.clone()));
        }
    }
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(div().text_size(px(12.0)).text_color(theme.text_default).child(title))
        .child(list)
}

#[allow(clippy::too_many_arguments)]
fn render_container_usage_col(
    title: &'static str,
    icon: &'static str,
    parts: Option<(String, &'static str)>,
    usage: Option<f64>,
    req: Option<f64>,
    lim: Option<f64>,
    req_str: Option<String>,
    lim_str: Option<String>,
    default_color: gpui::Hsla,
    theme: &ThemePalette,
) -> gpui::Div {
    let max_val = lim
        .filter(|&l| l > 0.0)
        .unwrap_or_else(|| usage.unwrap_or(0.0).max(req.unwrap_or(0.0)) / 0.8);
    let ratio = if max_val > 0.0 {
        (usage.unwrap_or(0.0) / max_val) as f32
    } else {
        0.0
    };
    let req_ratio = req.filter(|&r| r > 0.0 && max_val > 0.0).map(|r| (r / max_val) as f32);
    let bar_color = match (usage, lim) {
        (Some(u), Some(l)) if l > 0.0 && u / l > 0.95 => theme.danger_icon,
        (Some(u), Some(l)) if l > 0.0 && u / l > 0.90 => theme.warning_icon,
        _ => default_color,
    };

    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(icon_svg(icon, 12.0, bar_color))
                        .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child(title)),
                )
                .child(match parts {
                    Some((num, unit)) => div()
                        .flex()
                        .items_baseline()
                        .child(div().text_size(px(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(num))
                        .when(!unit.is_empty(), |el| {
                            el.child(div().pl(px(1.0)).text_size(px(11.0)).text_color(theme.text_subtle).child(unit))
                        }),
                    None => div().text_size(px(14.0)).text_color(theme.text_subtle).child("–"),
                }),
        )
        .child(
            div()
                .relative()
                .w_full()
                .h(px(7.0))
                .rounded(px(2.5))
                .bg(theme.bg_muted)
                .child(
                    div()
                        .h_full()
                        .rounded(px(2.5))
                        .bg(bar_color)
                        .w(gpui::relative(ratio.clamp(0.0, 1.0))),
                )
                .when_some(req_ratio.filter(|&rr| rr > 0.0 && rr <= 1.0), |el, rr| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(-1.5))
                            .bottom(px(-1.5))
                            .left(gpui::relative(rr.clamp(0.0, 1.0)))
                            .w(px(1.5))
                            .bg(theme.icon_muted),
                    )
                }),
        )
        .child(
            div()
                .pt(px(2.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .text_size(px(11.5))
                .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Allocation"))
                .child(
                    div().flex().items_center().gap(px(4.0))
                        .child(div().text_color(theme.text_subtle).child("Requests:"))
                        .child(div().text_color(theme.text_default).child(req_str.unwrap_or_else(|| "-".to_string()))),
                )
                .child(
                    div().flex().items_center().gap(px(4.0))
                        .child(div().text_color(theme.text_subtle).child("Limits:"))
                        .child(div().text_color(theme.text_default).child(lim_str.unwrap_or_else(|| "-".to_string()))),
                ),
        )
}
