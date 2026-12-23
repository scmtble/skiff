use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{ResourceItem, StatusSeverity, find_spec_by_path, helm_release_spec};
use crate::k8s::runtime;
use crate::k8s::watcher::fetch_resource_list;
use crate::theme::ThemePalette;
use crate::ui::components::{btn_ghost, card_container, empty_state, icon_svg, status_badge, status_dot};
use crate::ui::namespace_picker::{NamespacePicker, NamespacePickerEvent};
use crate::views::types::DetailSubTab;
use gpui::{Context, Entity, Subscription, div, prelude::*, px};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HealthMode {
    Cluster,
    Namespaces,
}

#[derive(Clone, Default)]
struct HealthSnapshot {
    nodes: Vec<ResourceItem>,
    pods: Vec<ResourceItem>,
    deployments: Vec<ResourceItem>,
    statefulsets: Vec<ResourceItem>,
    daemonsets: Vec<ResourceItem>,
    jobs: Vec<ResourceItem>,
    cronjobs: Vec<ResourceItem>,
    pdbs: Vec<ResourceItem>,
    releases: Vec<ResourceItem>,
    events: Vec<ResourceItem>,
    errors: Vec<String>,
}

pub enum HealthAction {
    OpenList(String),
    OpenDetail {
        context: String,
        namespace: Option<String>,
        name: String,
        path: String,
        subtab: DetailSubTab,
    },
    NamespacesChanged(Vec<String>),
}

pub struct HealthView {
    mode: HealthMode,
    loading: bool,
    snapshot: HealthSnapshot,
    pool: ClusterPool,
    contexts: Vec<String>,
    namespaces: Vec<String>,
    ns_picker: Entity<NamespacePicker>,
    pending_ns_emit: Option<Vec<String>>,
    _sub: Subscription,
    _fetch_task: Option<gpui::Task<()>>,
}

impl HealthView {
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
            mode: HealthMode::Cluster,
            loading: true,
            snapshot: HealthSnapshot::default(),
            pool,
            contexts,
            namespaces,
            ns_picker,
            pending_ns_emit: None,
            _sub: sub,
            _fetch_task: None,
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
            let mut snap = HealthSnapshot::default();
            let node_spec = find_spec_by_path("v1/Node", &[]).unwrap();
            let pod_spec = find_spec_by_path("v1/Pod", &[]).unwrap();
            let dep_spec = find_spec_by_path("apps/v1/Deployment", &[]).unwrap();
            let sts_spec = find_spec_by_path("apps/v1/StatefulSet", &[]).unwrap();
            let ds_spec = find_spec_by_path("apps/v1/DaemonSet", &[]).unwrap();
            let job_spec = find_spec_by_path("batch/v1/Job", &[]).unwrap();
            let cj_spec = find_spec_by_path("batch/v1/CronJob", &[]).unwrap();
            let pdb_spec = find_spec_by_path("policy/v1/PodDisruptionBudget", &[]).unwrap();
            let ev_spec = find_spec_by_path("events.k8s.io/v1/Event", &[]).unwrap();
            let helm_spec = helm_release_spec();

            for ctx in &contexts {
                if let Ok(v) = fetch_resource_list(&pool, ctx, &[], &node_spec).await {
                    snap.nodes.extend(v);
                }
                match fetch_resource_list(&pool, ctx, &namespaces, &pod_spec).await {
                    Ok(v) => snap.pods.extend(v),
                    Err(e) => snap.errors.push(format!("{ctx}: {e}")),
                }
                if let Ok(v) = fetch_resource_list(&pool, ctx, &namespaces, &dep_spec).await {
                    snap.deployments.extend(v);
                }
                if let Ok(v) = fetch_resource_list(&pool, ctx, &namespaces, &sts_spec).await {
                    snap.statefulsets.extend(v);
                }
                if let Ok(v) = fetch_resource_list(&pool, ctx, &namespaces, &ds_spec).await {
                    snap.daemonsets.extend(v);
                }
                if let Ok(v) = fetch_resource_list(&pool, ctx, &namespaces, &job_spec).await {
                    snap.jobs.extend(v);
                }
                if let Ok(v) = fetch_resource_list(&pool, ctx, &namespaces, &cj_spec).await {
                    snap.cronjobs.extend(v);
                }
                if let Ok(v) = fetch_resource_list(&pool, ctx, &namespaces, &pdb_spec).await {
                    snap.pdbs.extend(v);
                }
                if let Ok(v) = fetch_resource_list(&pool, ctx, &namespaces, &helm_spec).await {
                    snap.releases.extend(v);
                }
                if let Ok(mut v) = fetch_resource_list(&pool, ctx, &namespaces, &ev_spec).await {
                    v.retain(|e| e.status_text == "Warning");
                    snap.events.extend(v);
                }
            }
            snap.events.sort_by(|a, b| b.created_at.cmp(&a.created_at));
            snap.events.truncate(40);
            let _ = tx.send(snap).await;
        });

        self._fetch_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(snap) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    this.snapshot = snap;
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
        on_action: impl Fn(HealthAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if let Some(nss) = self.pending_ns_emit.take() {
            let oa = on_action.clone();
            window.defer(cx, move |w, cx| {
                oa(HealthAction::NamespacesChanged(nss), w, cx);
            });
        }

        // Compact top toolbar: [NamespacePicker] [Cluster | Namespaces] ... [Refresh]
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
                    .gap(px(8.0))
                    .child(self.ns_picker.clone())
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
                                    .id("health-mode-cluster")
                                    .px(px(10.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .bg(if self.mode == HealthMode::Cluster { theme.bg_card } else { theme.transparent() })
                                    .text_size(px(11.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if self.mode == HealthMode::Cluster { theme.text_strong } else { theme.text_subtle })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mode = HealthMode::Cluster;
                                        cx.notify();
                                    }))
                                    .child("Cluster"),
                            )
                            .child(
                                div()
                                    .id("health-mode-ns")
                                    .px(px(10.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .bg(if self.mode == HealthMode::Namespaces { theme.bg_card } else { theme.transparent() })
                                    .text_size(px(11.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if self.mode == HealthMode::Namespaces { theme.text_strong } else { theme.text_subtle })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mode = HealthMode::Namespaces;
                                        cx.notify();
                                    }))
                                    .child("Namespaces"),
                            ),
                    )
                    .when(self.loading, |el| {
                        el.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_subtle)
                                .child("Refreshing…"),
                        )
                    }),
            )
            .child(
                btn_ghost("health-refresh", theme)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                    .child(icon_svg("icons/refresh.svg", 13.0, theme.icon_default))
                    .child("Refresh"),
            );

        let mut body = div()
            .id("health-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(14.0));

        if !self.snapshot.errors.is_empty() {
            body = body.child(
                div()
                    .p(px(10.0))
                    .rounded(px(7.0))
                    .bg(theme.danger_bg_subtle)
                    .border_1()
                    .border_color(theme.danger_border_subtle)
                    .text_size(px(12.0))
                    .text_color(theme.danger_text)
                    .child(self.snapshot.errors.join(" · ")),
            );
        }

        match self.mode {
            HealthMode::Cluster => {
                let cards_data: Vec<(&str, &str, &[ResourceItem])> = vec![
                    ("Nodes", "v1/Node", &self.snapshot.nodes),
                    ("Pods", "v1/Pod", &self.snapshot.pods),
                    ("Deployments", "apps/v1/Deployment", &self.snapshot.deployments),
                    ("StatefulSets", "apps/v1/StatefulSet", &self.snapshot.statefulsets),
                    ("DaemonSets", "apps/v1/DaemonSet", &self.snapshot.daemonsets),
                    ("Jobs", "batch/v1/Job", &self.snapshot.jobs),
                    ("CronJobs", "batch/v1/CronJob", &self.snapshot.cronjobs),
                    ("Disruption Budgets", "policy/v1/PodDisruptionBudget", &self.snapshot.pdbs),
                    ("Helm Releases", "helm/v1/Release", &self.snapshot.releases),
                ];

                let mut grid = div().flex().flex_wrap().gap(px(10.0));
                for (title, path, items) in cards_data {
                    let total = items.len();
                    let ok = items.iter().filter(|i| i.severity == StatusSeverity::Healthy).count();
                    let prog = items.iter().filter(|i| i.severity == StatusSeverity::Progressing).count();
                    let warn = items.iter().filter(|i| i.severity == StatusSeverity::Warning).count();
                    let err = items.iter().filter(|i| i.severity == StatusSeverity::Error).count();
                    let neutral = total.saturating_sub(ok + prog + warn + err);
                    let oa = on_action.clone();
                    let path_owned = path.to_string();

                    let mut bar = div().flex().w_full().h(px(6.0)).rounded_full().overflow_hidden().bg(theme.bg_muted);
                    if total > 0 {
                        for (count, color) in [
                            (ok, theme.success_icon),
                            (prog, theme.info_icon),
                            (warn, theme.warning_icon),
                            (err, theme.danger_icon),
                            (neutral, theme.dataviz_neutral),
                        ] {
                            if count > 0 {
                                bar = bar.child(div().h_full().bg(color).w(gpui::relative(count as f32 / total as f32)));
                            }
                        }
                    }

                    grid = grid.child(
                        card_container(theme)
                            .id(gpui::SharedString::from(format!("health-card-{title}")))
                            .w(px(210.0))
                            .p(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .cursor_pointer()
                            .hover(|s| s.border_color(theme.brand_500.opacity(0.6)))
                            .on_click(cx.listener(move |_, _, window, cx| {
                                oa(HealthAction::OpenList(path_owned.clone()), window, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme.text_muted)
                                            .child(title.to_string()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(18.0))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme.text_strong)
                                            .child(total.to_string()),
                                    ),
                            )
                            .child(bar)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .text_size(px(11.0))
                                    .when(ok > 0, |el| el.child(div().text_color(theme.success_text).child(format!("{ok} ok"))))
                                    .when(prog > 0, |el| el.child(div().text_color(theme.info_text).child(format!("{prog} prog"))))
                                    .when(warn > 0, |el| el.child(div().text_color(theme.warning_text).child(format!("{warn} warn"))))
                                    .when(err > 0, |el| el.child(div().text_color(theme.danger_text).child(format!("{err} err"))))
                                    .when(total == 0, |el| el.child(div().text_color(theme.text_placeholder).child("None"))),
                            ),
                    );
                }
                body = body.child(grid);

                // Issues section
                let mut issues: Vec<&ResourceItem> = Vec::new();
                for list in [&self.snapshot.pods, &self.snapshot.deployments, &self.snapshot.statefulsets, &self.snapshot.daemonsets, &self.snapshot.nodes] {
                    for item in list {
                        if matches!(item.severity, StatusSeverity::Error | StatusSeverity::Warning) {
                            issues.push(item);
                        }
                    }
                }
                issues.sort_by(|a, b| a.severity.cmp(&b.severity).then(a.name.cmp(&b.name)));
                issues.truncate(20);

                let mut issues_card = card_container(theme)
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(14.0))
                            .py(px(10.0))
                            .border_b_1()
                            .border_color(theme.border_card)
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_strong)
                                    .child(format!("Issues & Unhealthy Resources ({})", issues.len())),
                            ),
                    );

                if issues.is_empty() {
                    issues_card = issues_card.child(
                        div()
                            .px(px(14.0))
                            .py(px(18.0))
                            .text_size(px(12.0))
                            .text_color(theme.success_text)
                            .child("All workloads and nodes look healthy."),
                    );
                } else {
                    for (idx, item) in issues.iter().enumerate() {
                        let ctx_n = item.context.clone();
                        let ns_n = item.namespace.clone();
                        let nm = item.name.clone();
                        let path = match item.kind.as_str() {
                            "Pod" => "v1/Pod",
                            "Node" => "v1/Node",
                            "Deployment" => "apps/v1/Deployment",
                            "StatefulSet" => "apps/v1/StatefulSet",
                            "DaemonSet" => "apps/v1/DaemonSet",
                            _ => "v1/Pod",
                        }.to_string();
                        let oa = on_action.clone();
                        issues_card = issues_card.child(
                            div()
                                .id(("issue-row", idx))
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(14.0))
                                .py(px(8.0))
                                .border_b_1()
                                .border_color(theme.border_subtle)
                                .hover(|s| s.bg(theme.bg_hover))
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    oa(
                                        HealthAction::OpenDetail {
                                            context: ctx_n.clone(),
                                            namespace: ns_n.clone(),
                                            name: nm.clone(),
                                            path: path.clone(),
                                            subtab: DetailSubTab::Overview,
                                        },
                                        window,
                                        cx,
                                    );
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .min_w_0()
                                        .child(status_dot(item.severity, 7.0, theme))
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_subtle)
                                                .w(px(88.0))
                                                .child(item.kind.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(theme.text_default)
                                                .child(item.name.clone()),
                                        )
                                        .when_some(item.namespace.clone(), |el, ns| {
                                            el.child(div().text_size(px(11.5)).text_color(theme.text_subtle).child(ns))
                                        }),
                                )
                                .child(status_badge(item.status_text.clone(), item.severity, theme)),
                        );
                    }
                }
                body = body.child(issues_card);

                // Recent Warnings
                let mut ev_card = card_container(theme)
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(14.0))
                            .py(px(10.0))
                            .border_b_1()
                            .border_color(theme.border_card)
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_strong)
                                    .child(format!("Recent Warning Events ({})", self.snapshot.events.len())),
                            ),
                    );
                if self.snapshot.events.is_empty() {
                    ev_card = ev_card.child(
                        div()
                            .px(px(14.0))
                            .py(px(16.0))
                            .text_size(px(12.0))
                            .text_color(theme.text_subtle)
                            .child("No recent warning events."),
                    );
                } else {
                    for (idx, ev) in self.snapshot.events.iter().take(15).enumerate() {
                        let reason = ev.columns.get(1).cloned().unwrap_or_default();
                        let obj = ev.columns.get(3).cloned().unwrap_or_default();
                        let msg = ev.columns.get(4).cloned().unwrap_or_default();
                        let age = ev.columns.get(6).cloned().unwrap_or_default();
                        ev_card = ev_card.child(
                            div()
                                .id(("warn-ev", idx))
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .px(px(14.0))
                                .py(px(7.0))
                                .border_b_1()
                                .border_color(theme.border_subtle)
                                .text_size(px(12.0))
                                .child(status_dot(StatusSeverity::Warning, 6.0, theme))
                                .child(div().w(px(120.0)).flex_shrink_0().text_color(theme.warning_text).font_weight(gpui::FontWeight::MEDIUM).child(reason))
                                .child(div().w(px(180.0)).flex_shrink_0().overflow_hidden().text_ellipsis().text_color(theme.text_muted).font_family(crate::theme::MONO_FONT).text_size(px(11.0)).child(obj))
                                .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().text_color(theme.text_subtle).child(msg))
                                .child(div().w(px(48.0)).flex_shrink_0().text_right().text_color(theme.text_placeholder).font_family(crate::theme::MONO_FONT).text_size(px(11.0)).child(age)),
                        );
                    }
                }
                body = body.child(ev_card);
            }
            HealthMode::Namespaces => {
                let mut by_ns: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
                for p in &self.snapshot.pods {
                    let ns = p.namespace.clone().unwrap_or_else(|| "default".to_string());
                    let entry = by_ns.entry(ns).or_insert((0, 0, 0));
                    entry.0 += 1;
                    if matches!(p.severity, StatusSeverity::Error | StatusSeverity::Warning) {
                        entry.1 += 1;
                    }
                }
                for e in &self.snapshot.events {
                    let ns = e.namespace.clone().unwrap_or_else(|| "default".to_string());
                    by_ns.entry(ns).or_insert((0, 0, 0)).2 += 1;
                }

                if by_ns.is_empty() {
                    body = body.child(empty_state(
                        "icons/kubernetes.svg",
                        "No namespaces with activity",
                        "Select a cluster or refresh to inspect namespace health",
                        theme,
                    ));
                } else {
                    let mut grid = div().flex().flex_wrap().gap(px(12.0));
                    for (ns, (pods, issues, warns)) in by_ns {
                        let sev = if issues > 0 { StatusSeverity::Error } else if warns > 0 { StatusSeverity::Warning } else { StatusSeverity::Healthy };
                        grid = grid.child(
                            card_container(theme)
                                .w(px(260.0))
                                .p(px(14.0))
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(ns))
                                        .child(status_dot(sev, 8.0, theme)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(12.0))
                                        .text_size(px(11.5))
                                        .text_color(theme.text_subtle)
                                        .child(format!("{pods} pods"))
                                        .child(div().text_color(if issues > 0 { theme.danger_text } else { theme.text_subtle }).child(format!("{issues} issues")))
                                        .child(div().text_color(if warns > 0 { theme.warning_text } else { theme.text_subtle }).child(format!("{warns} warnings"))),
                                ),
                        );
                    }
                    body = body.child(grid);
                }
            }
        }

        div()
            .id("health-view-root")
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
