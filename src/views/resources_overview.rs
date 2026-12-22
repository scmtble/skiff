use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{
    ResourceItem, find_spec_by_path, format_bytes, format_cpu, parse_cpu_millicores, parse_memory_bytes,
};
use crate::k8s::runtime;
use crate::k8s::watcher::{fetch_node_metrics, fetch_pod_metrics, fetch_resource_list};
use crate::theme::ThemePalette;
use crate::ui::components::{btn_ghost, card_container, empty_state, icon_svg, progress_bar};
use crate::ui::namespace_picker::{NamespacePicker, NamespacePickerEvent};
use gpui::{Context, Entity, Subscription, div, prelude::*, px};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkloadFilter {
    NearLimit,
    OverRequest,
    UnusedRequests,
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

pub struct ResourcesOverviewView {
    pool: ClusterPool,
    contexts: Vec<String>,
    namespaces: Vec<String>,
    ns_picker: Entity<NamespacePicker>,
    pending_ns_emit: Option<Vec<String>>,
    loading: bool,
    filter: WorkloadFilter,
    nodes: Vec<NodeUsage>,
    pods: Vec<ResourceItem>,
    has_metrics: bool,
    _sub: Subscription,
    _task: Option<gpui::Task<()>>,
}

impl ResourcesOverviewView {
    pub fn new(
        pool: ClusterPool,
        contexts: Vec<String>,
        namespaces: Vec<String>,
        available_namespaces: Vec<String>,
        theme: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Self {
        let ns_picker = cx.new(|cx| NamespacePicker::new(available_namespaces, namespaces.clone(), theme, cx));
        let sub = cx.subscribe(&ns_picker, |this, _, ev: &NamespacePickerEvent, cx| {
            let NamespacePickerEvent::Changed(nss) = ev;
            this.namespaces = nss.clone();
            this.pending_ns_emit = Some(nss.clone());
            this.refresh(cx);
        });
        let mut view = Self {
            pool,
            contexts,
            namespaces,
            ns_picker,
            pending_ns_emit: None,
            loading: true,
            filter: WorkloadFilter::NearLimit,
            nodes: Vec::new(),
            pods: Vec::new(),
            has_metrics: false,
            _sub: sub,
            _task: None,
        };
        view.refresh(cx);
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
            self.refresh(cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        let pool = self.pool.clone();
        let contexts = self.contexts.clone();
        let namespaces = self.namespaces.clone();
        let (tx, rx) = async_channel::bounded(1);

        runtime::spawn(async move {
            let node_spec = find_spec_by_path("v1/Node", &[]).unwrap();
            let pod_spec = find_spec_by_path("v1/Pod", &[]).unwrap();
            let mut node_usages = Vec::new();
            let mut all_pods = Vec::new();
            let mut any_metrics = false;

            for ctx in &contexts {
                let raw_nodes = fetch_resource_list(&pool, ctx, &[], &node_spec).await.unwrap_or_default();
                let mut ctx_pods = fetch_resource_list(&pool, ctx, &namespaces, &pod_spec).await.unwrap_or_default();
                let n_metrics = fetch_node_metrics(&pool, ctx).await;
                let p_metrics = fetch_pod_metrics(&pool, ctx, None).await;
                if !n_metrics.is_empty() || !p_metrics.is_empty() {
                    any_metrics = true;
                }

                let mut pods_per_node: HashMap<String, usize> = HashMap::new();
                for pod in &mut ctx_pods {
                    if let Some(nn) = pod.raw.pointer("/spec/nodeName").and_then(|v| v.as_str()) {
                        *pods_per_node.entry(nn.to_string()).or_insert(0) += 1;
                    }
                    let key = format!("{}/{}", pod.namespace.as_deref().unwrap_or(""), pod.name);
                    if let Some(pm) = p_metrics.get(&key) {
                        pod.apply_metrics(Some(pm.cpu_m), Some(pm.mem_bytes));
                    }
                }

                for n in raw_nodes {
                    let cpu_cap = n.raw.pointer("/status/allocatable/cpu").and_then(|v| v.as_str()).and_then(parse_cpu_millicores).unwrap_or(1000.0);
                    let mem_cap = n.raw.pointer("/status/allocatable/memory").and_then(|v| v.as_str()).and_then(parse_memory_bytes).unwrap_or(1);
                    let pods_alloc = n.raw.pointer("/status/allocatable/pods").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()).unwrap_or(110);
                    let m = n_metrics.get(&n.name);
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
            let _ = tx.send((node_usages, all_pods, any_metrics)).await;
        });

        self._task = Some(cx.spawn(async move |this, cx| {
            if let Ok((nodes, pods, has_metrics)) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    this.nodes = nodes;
                    this.pods = pods;
                    this.has_metrics = has_metrics;
                    this.loading = false;
                    cx.notify();
                });
            }
        }));
    }

    pub fn render_view(
        &mut self,
        theme: &ThemePalette,
        window: &mut gpui::Window,
        on_ns_change: impl Fn(Vec<String>, &mut gpui::Window, &mut gpui::App) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if let Some(nss) = self.pending_ns_emit.take() {
            window.defer(cx, move |w, cx| {
                on_ns_change(nss, w, cx);
            });
        }

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(44.0))
            .px(px(12.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex_shrink_0()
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
                btn_ghost("res-refresh", theme)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                    .child(icon_svg("icons/refresh.svg", 13.0, theme.icon_default))
                    .child("Refresh"),
            );

        let mut body = div()
            .id("res-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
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

        // Workloads table
        let mut filtered_pods: Vec<&ResourceItem> = self
            .pods
            .iter()
            .filter(|p| match self.filter {
                WorkloadFilter::NearLimit => p.cpu_lim_m.is_some() || p.mem_lim_bytes.is_some() || p.cpu_usage_m.is_some(),
                WorkloadFilter::OverRequest => {
                    let over_cpu = match (p.cpu_usage_m, p.cpu_req_m) {
                        (Some(u), Some(r)) => u > r,
                        _ => false,
                    };
                    let over_mem = match (p.mem_usage_bytes, p.mem_req_bytes) {
                        (Some(u), Some(r)) => u > r,
                        _ => false,
                    };
                    over_cpu || over_mem
                }
                WorkloadFilter::UnusedRequests => p.cpu_req_m.is_some() || p.mem_req_bytes.is_some(),
            })
            .collect();
        filtered_pods.truncate(50);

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
                .child(div().flex_1().child("Pod"))
                .child(div().w(px(120.0)).child("Namespace"))
                .child(div().w(px(110.0)).text_right().child("CPU Usage / Req"))
                .child(div().w(px(120.0)).text_right().child("Mem Usage / Req")),
        );

        if filtered_pods.is_empty() {
            wl_card = wl_card.child(
                div().p(px(18.0)).text_size(px(12.0)).text_color(theme.text_subtle).child("No pods match this utilization filter."),
            );
        } else {
            for (i, p) in filtered_pods.iter().enumerate() {
                let cpu_str = format!(
                    "{} / {}",
                    p.cpu_usage_m.map(format_cpu).unwrap_or_else(|| "–".into()),
                    p.cpu_req_m.map(format_cpu).unwrap_or_else(|| "–".into()),
                );
                let mem_str = format!(
                    "{} / {}",
                    p.mem_usage_bytes.map(format_bytes).unwrap_or_else(|| "–".into()),
                    p.mem_req_bytes.map(format_bytes).unwrap_or_else(|| "–".into()),
                );
                wl_card = wl_card.child(
                    div()
                        .id(("res-pod", i))
                        .flex()
                        .items_center()
                        .px(px(14.0))
                        .py(px(7.0))
                        .border_b_1()
                        .border_color(theme.border_subtle)
                        .text_size(px(12.0))
                        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().text_color(theme.text_default).child(p.name.clone()))
                        .child(div().w(px(120.0)).overflow_hidden().text_ellipsis().text_color(theme.text_subtle).child(p.namespace.clone().unwrap_or_default()))
                        .child(div().w(px(110.0)).text_right().font_family(crate::theme::MONO_FONT).text_size(px(11.0)).text_color(theme.text_muted).child(cpu_str))
                        .child(div().w(px(120.0)).text_right().font_family(crate::theme::MONO_FONT).text_size(px(11.0)).text_color(theme.text_muted).child(mem_str)),
                );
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
                    .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_default).child("Workloads"))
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
                                        cx.notify();
                                    }))
                                    .child(label)
                            })),
                    ),
            )
            .child(wl_card);

        body = body.child(wl_section);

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
            .child(body)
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
