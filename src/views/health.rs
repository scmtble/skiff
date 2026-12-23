use crate::k8s::cache::{WatchSubscription, wait_any_change};
use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{ResourceItem, StatusSeverity, find_spec_by_path, helm_release_spec};
use crate::k8s::runtime;
use crate::theme::ThemePalette;
use crate::ui::components::{
    btn_ghost, card_container, empty_state, icon_svg, no_window_drag, status_badge, status_dot,
    window_header_bar,
};
use crate::ui::namespace_picker::{NamespacePicker, NamespacePickerEvent};
use crate::views::types::DetailSubTab;
use gpui::{Context, Entity, Subscription, div, prelude::*, px};
use std::collections::{BTreeMap, HashSet};
use tokio::task::AbortHandle;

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
    expanded_namespaces: HashSet<String>,
    loading: bool,
    snapshot: HealthSnapshot,
    pool: ClusterPool,
    contexts: Vec<String>,
    namespaces: Vec<String>,
    ns_picker: Entity<NamespacePicker>,
    pending_ns_emit: Option<Vec<String>>,
    watch_abort: Option<AbortHandle>,
    _sub: Subscription,
    _fetch_task: Option<gpui::Task<()>>,
}

impl Drop for HealthView {
    fn drop(&mut self) {
        if let Some(h) = self.watch_abort.take() {
            h.abort();
        }
    }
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
            this.start_watch(false, cx);
        });
        let mut view = Self {
            mode: HealthMode::Cluster,
            expanded_namespaces: HashSet::new(),
            loading: true,
            snapshot: HealthSnapshot::default(),
            pool,
            contexts,
            namespaces,
            ns_picker,
            pending_ns_emit: None,
            watch_abort: None,
            _sub: sub,
            _fetch_task: None,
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

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.start_watch(true, cx);
    }

    fn start_watch(&mut self, force_resync: bool, cx: &mut Context<Self>) {
        if let Some(h) = self.watch_abort.take() {
            h.abort();
        }
        self._fetch_task = None;

        let store = self.pool.store().clone();
        let specs = [
            find_spec_by_path("v1/Node", &[]).unwrap(),
            find_spec_by_path("v1/Pod", &[]).unwrap(),
            find_spec_by_path("apps/v1/Deployment", &[]).unwrap(),
            find_spec_by_path("apps/v1/StatefulSet", &[]).unwrap(),
            find_spec_by_path("apps/v1/DaemonSet", &[]).unwrap(),
            find_spec_by_path("batch/v1/Job", &[]).unwrap(),
            find_spec_by_path("batch/v1/CronJob", &[]).unwrap(),
            find_spec_by_path("policy/v1/PodDisruptionBudget", &[]).unwrap(),
            helm_release_spec(),
            find_spec_by_path("events.k8s.io/v1/Event", &[]).unwrap(),
        ];

        // 0ms Instant Hydration from shared ResourceStore
        let mut init_snap = HealthSnapshot::default();
        let mut hydrated_any = false;
        for ctx in &self.contexts {
            if let Some(v) = store.query(ctx, &[], &specs[0]) { hydrated_any = true; init_snap.nodes.extend(v); }
            if let Some(v) = store.query(ctx, &self.namespaces, &specs[1]) { hydrated_any = true; init_snap.pods.extend(v); }
            if let Some(v) = store.query(ctx, &self.namespaces, &specs[2]) { hydrated_any = true; init_snap.deployments.extend(v); }
            if let Some(v) = store.query(ctx, &self.namespaces, &specs[3]) { hydrated_any = true; init_snap.statefulsets.extend(v); }
            if let Some(v) = store.query(ctx, &self.namespaces, &specs[4]) { hydrated_any = true; init_snap.daemonsets.extend(v); }
            if let Some(v) = store.query(ctx, &self.namespaces, &specs[5]) { hydrated_any = true; init_snap.jobs.extend(v); }
            if let Some(v) = store.query(ctx, &self.namespaces, &specs[6]) { hydrated_any = true; init_snap.cronjobs.extend(v); }
            if let Some(v) = store.query(ctx, &self.namespaces, &specs[7]) { hydrated_any = true; init_snap.pdbs.extend(v); }
            if let Some(v) = store.query(ctx, &self.namespaces, &specs[8]) { hydrated_any = true; init_snap.releases.extend(v); }
            if let Some(mut v) = store.query(ctx, &self.namespaces, &specs[9]) {
                hydrated_any = true;
                v.retain(|e| e.status_text == "Warning");
                init_snap.events.extend(v);
            }
        }
        init_snap.events.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        init_snap.events.truncate(40);
        self.snapshot = init_snap;
        self.loading = !self.contexts.is_empty() && !hydrated_any;
        cx.notify();

        if self.contexts.is_empty() {
            return;
        }

        let pool = self.pool.clone();
        let contexts = self.contexts.clone();
        let namespaces = self.namespaces.clone();
        let (tx, rx) = async_channel::bounded::<(HealthSnapshot, bool)>(4);

        let handle = runtime::spawn(async move {
            let store = pool.store().clone();
            let mut subs: Vec<(usize, WatchSubscription)> = Vec::new();
            for ctx in &contexts {
                for (kind_idx, sp) in specs.iter().enumerate() {
                    let ns_scope: &[String] = if kind_idx == 0 { &[] } else { &namespaces };
                    let sub = if force_resync {
                        store.force_resync(&pool, ctx, ns_scope, sp)
                    } else {
                        store.subscribe(&pool, ctx, ns_scope, sp)
                    };
                    subs.push((kind_idx, sub));
                }
            }

            let build_snap = |subs: &[(usize, WatchSubscription)]| {
                let mut snap = HealthSnapshot::default();
                let mut pods_loading = false;
                for (kind_idx, sub) in subs {
                    let sp = &specs[*kind_idx];
                    let ns_scope: &[String] = if *kind_idx == 0 { &[] } else { &namespaces };
                    let items = sub.items(ns_scope, sp.namespaced);
                    let st = sub.status();
                    if *kind_idx == 1 {
                        if st.loading {
                            pods_loading = true;
                        }
                        if let Some(err) = st.error {
                            snap.errors.push(format!("{}: {err}", sub.context()));
                        }
                    }
                    match kind_idx {
                        0 => snap.nodes.extend(items),
                        1 => snap.pods.extend(items),
                        2 => snap.deployments.extend(items),
                        3 => snap.statefulsets.extend(items),
                        4 => snap.daemonsets.extend(items),
                        5 => snap.jobs.extend(items),
                        6 => snap.cronjobs.extend(items),
                        7 => snap.pdbs.extend(items),
                        8 => snap.releases.extend(items),
                        9 => snap.events.extend(items.into_iter().filter(|e| e.status_text == "Warning")),
                        _ => {}
                    }
                }
                snap.events.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                snap.events.truncate(40);
                let is_loading = pods_loading && snap.pods.is_empty() && snap.nodes.is_empty();
                (snap, is_loading)
            };

            let initial = build_snap(&subs);
            if tx.send(initial).await.is_err() {
                return;
            }

            let mut raw_subs: Vec<WatchSubscription> = subs.into_iter().map(|(_, s)| s).collect();
            let kinds: Vec<usize> = (0..contexts.len()).flat_map(|_| 0..specs.len()).collect();

            loop {
                if !wait_any_change(&mut raw_subs).await {
                    break;
                }
                let mut snap = HealthSnapshot::default();
                let mut pods_loading = false;
                for (idx, sub) in raw_subs.iter().enumerate() {
                    let kind_idx = kinds[idx];
                    let sp = &specs[kind_idx];
                    let ns_scope: &[String] = if kind_idx == 0 { &[] } else { &namespaces };
                    let items = sub.items(ns_scope, sp.namespaced);
                    let st = sub.status();
                    if kind_idx == 1 {
                        if st.loading {
                            pods_loading = true;
                        }
                        if let Some(err) = st.error {
                            snap.errors.push(format!("{}: {err}", sub.context()));
                        }
                    }
                    match kind_idx {
                        0 => snap.nodes.extend(items),
                        1 => snap.pods.extend(items),
                        2 => snap.deployments.extend(items),
                        3 => snap.statefulsets.extend(items),
                        4 => snap.daemonsets.extend(items),
                        5 => snap.jobs.extend(items),
                        6 => snap.cronjobs.extend(items),
                        7 => snap.pdbs.extend(items),
                        8 => snap.releases.extend(items),
                        9 => snap.events.extend(items.into_iter().filter(|e| e.status_text == "Warning")),
                        _ => {}
                    }
                }
                snap.events.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                snap.events.truncate(40);
                let is_loading = pods_loading && snap.pods.is_empty() && snap.nodes.is_empty();
                if tx.send((snap, is_loading)).await.is_err() {
                    break;
                }
            }
        });
        self.watch_abort = Some(handle.abort_handle());

        self._fetch_task = Some(cx.spawn(async move |this, cx| {
            while let Ok((snap, loading)) = rx.recv().await {
                let ok = this.update(cx, |this, cx| {
                    this.snapshot = snap;
                    this.loading = loading;
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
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
                    .gap(px(8.0))
                    .child(self.ns_picker.clone())
                    .child(
                        no_window_drag(
                            div()
                                .flex()
                                .p(px(2.0))
                                .rounded(px(6.0))
                                .bg(theme.bg_muted)
                                .border_1()
                                .border_color(theme.border_default),
                        )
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
            .w_full()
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
                        let obj = ev.columns.get(1).cloned().unwrap_or_default();
                        let reason = ev.columns.get(2).cloned().unwrap_or_default();
                        let msg = ev.columns.get(3).cloned().unwrap_or_default();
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
                // 1:1 Aptakube Health -> Namespaces expandable table (`eC` / `tC` / `lC` / `uC`)
                struct NsHealthRow<'a> {
                    pods_total: usize,
                    pods_ok: usize,
                    pods_prog: usize,
                    pods_warn: usize,
                    pods_err: usize,
                    workloads_total: usize,
                    workloads_ok: usize,
                    workloads_worst: StatusSeverity,
                    issues: Vec<(&'a ResourceItem, &'static str)>,
                    last_hour_buckets: [usize; 12],
                    last_hour_has_err: [bool; 12],
                    reason_counts: BTreeMap<String, (usize, bool)>,
                }

                let mut by_ns: BTreeMap<String, NsHealthRow<'_>> = BTreeMap::new();
                let new_row = || NsHealthRow {
                    pods_total: 0,
                    pods_ok: 0,
                    pods_prog: 0,
                    pods_warn: 0,
                    pods_err: 0,
                    workloads_total: 0,
                    workloads_ok: 0,
                    workloads_worst: StatusSeverity::Healthy,
                    issues: Vec::new(),
                    last_hour_buckets: [0; 12],
                    last_hour_has_err: [false; 12],
                    reason_counts: BTreeMap::new(),
                };
                let sev_rank = |s: StatusSeverity| -> u8 {
                    match s {
                        StatusSeverity::Error => 0,
                        StatusSeverity::Warning => 1,
                        StatusSeverity::Progressing => 2,
                        StatusSeverity::Healthy => 3,
                        StatusSeverity::Neutral => 4,
                    }
                };

                let now = chrono::Utc::now();

                for p in &self.snapshot.pods {
                    let ns = p.namespace.clone().unwrap_or_else(|| "default".to_string());
                    let row = by_ns.entry(ns).or_insert_with(new_row);
                    row.pods_total += 1;
                    match p.severity {
                        StatusSeverity::Healthy => row.pods_ok += 1,
                        StatusSeverity::Progressing => row.pods_prog += 1,
                        StatusSeverity::Warning => {
                            row.pods_warn += 1;
                            row.issues.push((p, "v1/Pod"));
                        }
                        StatusSeverity::Error => {
                            row.pods_err += 1;
                            row.issues.push((p, "v1/Pod"));
                        }
                        StatusSeverity::Neutral => {}
                    }
                    // Track pod restarts in "Warnings and restarts" & Last hour sparkline
                    let restarts = p
                        .columns
                        .get(3)
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(0);
                    if restarts > 0 {
                        let entry = row
                            .reason_counts
                            .entry("Restarted".to_string())
                            .or_insert((0, false));
                        entry.0 += restarts;
                        entry.1 = true;
                        // Place recent restart activity into latest bucket if pod updated within 1h
                        if let Some(ts) = p.created_at {
                            let mins = (now - ts).num_minutes();
                            if (0..60).contains(&mins) {
                                let b = (11usize).saturating_sub((mins / 5) as usize);
                                row.last_hour_buckets[b] += 1;
                                row.last_hour_has_err[b] = true;
                            }
                        }
                    }
                }

                let workload_lists: [(&[ResourceItem], &'static str); 5] = [
                    (&self.snapshot.deployments, "apps/v1/Deployment"),
                    (&self.snapshot.statefulsets, "apps/v1/StatefulSet"),
                    (&self.snapshot.daemonsets, "apps/v1/DaemonSet"),
                    (&self.snapshot.jobs, "batch/v1/Job"),
                    (&self.snapshot.cronjobs, "batch/v1/CronJob"),
                ];
                for (items, path) in workload_lists {
                    for w in items {
                        let ns = w.namespace.clone().unwrap_or_else(|| "default".to_string());
                        let row = by_ns.entry(ns).or_insert_with(new_row);
                        row.workloads_total += 1;
                        if matches!(w.severity, StatusSeverity::Healthy | StatusSeverity::Neutral) {
                            row.workloads_ok += 1;
                        }
                        if sev_rank(w.severity) < sev_rank(row.workloads_worst) {
                            row.workloads_worst = w.severity;
                        }
                        if matches!(w.severity, StatusSeverity::Error | StatusSeverity::Warning) {
                            row.issues.push((w, path));
                        }
                    }
                }

                for r in &self.snapshot.releases {
                    if matches!(r.severity, StatusSeverity::Error | StatusSeverity::Warning) {
                        let ns = r.namespace.clone().unwrap_or_else(|| "default".to_string());
                        let row = by_ns.entry(ns).or_insert_with(new_row);
                        row.issues.push((r, "helm/v1/Release"));
                    }
                }

                for e in &self.snapshot.events {
                    let ns = e.namespace.clone().unwrap_or_else(|| "default".to_string());
                    let row = by_ns.entry(ns).or_insert_with(new_row);
                    let reason = e
                        .columns
                        .get(2)
                        .cloned()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Warning".to_string());
                    let cnt = e
                        .columns
                        .get(5)
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(1)
                        .max(1);
                    let entry = row.reason_counts.entry(reason).or_insert((0, false));
                    entry.0 += cnt;
                    if let Some(ts) = e.created_at {
                        let mins = (now - ts).num_minutes();
                        if (0..60).contains(&mins) {
                            let b = (11usize).saturating_sub((mins / 5) as usize);
                            row.last_hour_buckets[b] += cnt;
                        }
                    }
                }

                if by_ns.is_empty() {
                    body = body.child(empty_state(
                        "icons/kubernetes.svg",
                        "No namespaces with activity",
                        "Select a cluster or refresh to inspect namespace health",
                        theme,
                    ));
                } else {
                    // Sort namespaces: worst health first, then issue count desc, then alphabetical
                    let mut rows_sorted: Vec<(String, NsHealthRow<'_>, StatusSeverity)> = by_ns
                        .into_iter()
                        .map(|(ns, r)| {
                            let health = if r.pods_err > 0
                                || r.issues.iter().any(|(it, _)| it.severity == StatusSeverity::Error)
                            {
                                StatusSeverity::Error
                            } else if r.pods_warn > 0
                                || !r.issues.is_empty()
                                || !r.reason_counts.is_empty()
                            {
                                StatusSeverity::Warning
                            } else if r.pods_prog > 0 {
                                StatusSeverity::Progressing
                            } else {
                                StatusSeverity::Healthy
                            };
                            (ns, r, health)
                        })
                        .collect();
                    rows_sorted.sort_by(|a, b| {
                        sev_rank(a.2)
                            .cmp(&sev_rank(b.2))
                            .then_with(|| b.1.issues.len().cmp(&a.1.issues.len()))
                            .then_with(|| a.0.cmp(&b.0))
                    });

                    let mut tbl = div().w_full().min_w(px(780.0)).flex().flex_col();
                    // Header row (exact Aptakube columns)
                    tbl = tbl.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .h(px(34.0))
                            .px(px(6.0))
                            .border_b_1()
                            .border_color(theme.border_default)
                            .text_size(px(12.0))
                            .text_color(theme.text_subtle)
                            .child(div().w(px(20.0)).flex_shrink_0())
                            .child(div().flex_1().min_w(px(160.0)).child("Namespace"))
                            .child(div().w(px(124.0)).flex_shrink_0().child("Pods"))
                            .child(div().w(px(88.0)).flex_shrink_0().child("Workloads"))
                            .child(div().w(px(96.0)).flex_shrink_0().child("Issues"))
                            .child(div().w(px(128.0)).flex_shrink_0().child("Last hour"))
                            .child(div().flex_1().min_w(px(180.0)).child("Warnings and restarts")),
                    );

                    for (ns_idx, (ns, row, health)) in rows_sorted.into_iter().enumerate() {
                        let is_expanded = self.expanded_namespaces.contains(&ns);
                        let has_details = !row.issues.is_empty() || !row.reason_counts.is_empty();
                        let ns_toggle = ns.clone();

                        // Pods cell: ok/total + segmented health bar
                        let pods_cell = if row.pods_total == 0 {
                            div().text_size(px(12.5)).text_color(theme.text_placeholder).child("—")
                        } else {
                            let tot = row.pods_total as f32;
                            let count_color = if row.pods_err > 0 {
                                theme.danger_text
                            } else if row.pods_warn > 0 {
                                theme.warning_text
                            } else {
                                theme.text_muted
                            };
                            let mut bar = div()
                                .flex_1()
                                .min_w(px(36.0))
                                .h(px(5.0))
                                .rounded(px(3.0))
                                .bg(theme.bg_muted)
                                .overflow_hidden()
                                .flex();
                            for (cnt, col) in [
                                (row.pods_ok, theme.success_icon),
                                (row.pods_prog, theme.info_icon),
                                (row.pods_warn, theme.warning_icon),
                                (row.pods_err, theme.danger_icon),
                            ] {
                                if cnt > 0 {
                                    bar = bar.child(div().h_full().w(gpui::relative(cnt as f32 / tot)).bg(col));
                                }
                            }
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .min_w(px(38.0))
                                        .text_size(px(12.5))
                                        .text_color(count_color)
                                        .child(format!("{}/{}", row.pods_ok, row.pods_total)),
                                )
                                .child(bar)
                        };

                        // Workloads cell
                        let wl_color = match row.workloads_worst {
                            StatusSeverity::Error => theme.danger_text,
                            StatusSeverity::Warning => theme.warning_text,
                            _ => theme.text_muted,
                        };
                        let workloads_cell = if row.workloads_total == 0 {
                            div().text_size(px(12.5)).text_color(theme.text_placeholder).child("—")
                        } else {
                            div()
                                .text_size(px(12.5))
                                .text_color(wl_color)
                                .child(format!("{}/{}", row.workloads_ok, row.workloads_total))
                        };

                        // Issues badge cell
                        let issue_cnt = row.issues.len();
                        let issues_cell = if issue_cnt == 0 {
                            div().text_size(px(12.5)).text_color(theme.text_placeholder).child("—")
                        } else {
                            status_badge(
                                format!("{issue_cnt} {}", if issue_cnt == 1 { "issue" } else { "issues" }),
                                health,
                                theme,
                            )
                        };

                        // Last hour 12-bucket sparkline (5-minute bins over past 60m)
                        let max_b = row.last_hour_buckets.iter().copied().max().unwrap_or(0);
                        let mut spark = div()
                            .flex()
                            .items_end()
                            .gap(px(2.0))
                            .h(px(18.0))
                            .w(px(116.0));
                        for b in 0..12 {
                            let val = row.last_hour_buckets[b];
                            let h_px = if val == 0 || max_b == 0 {
                                2.0
                            } else {
                                (3.0 + (val as f32 / max_b as f32) * 15.0).min(18.0)
                            };
                            let col = if val == 0 {
                                theme.border_default
                            } else if row.last_hour_has_err[b] {
                                theme.danger_icon
                            } else {
                                theme.warning_icon
                            };
                            spark = spark.child(div().flex_1().h(px(h_px)).rounded(px(1.0)).bg(col));
                        }

                        // Warnings and restarts summary cell
                        let mut reasons_sorted: Vec<(String, usize, bool)> = row
                            .reason_counts
                            .into_iter()
                            .map(|(k, (c, is_err))| (k, c, is_err))
                            .collect();
                        reasons_sorted.sort_by(|a, b| b.1.cmp(&a.1));
                        let summary_cell = if reasons_sorted.is_empty() {
                            div()
                                .text_size(px(12.5))
                                .text_color(theme.text_placeholder)
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child("No warnings or restarts")
                        } else {
                            let mut s_row = div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .overflow_hidden()
                                .whitespace_nowrap();
                            for (ri, (rname, rcnt, is_err)) in reasons_sorted.iter().take(3).enumerate() {
                                if ri > 0 {
                                    s_row = s_row.child(div().text_size(px(12.0)).text_color(theme.text_placeholder).child("·"));
                                }
                                s_row = s_row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(3.0))
                                        .text_size(px(12.5))
                                        .child(
                                            div()
                                                .text_color(if *is_err { theme.danger_text } else { theme.warning_text })
                                                .child(rname.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(theme.text_subtle)
                                                .child(format!("×{rcnt}")),
                                        ),
                                );
                            }
                            s_row
                        };

                        tbl = tbl.child(
                            div()
                                .id(("health-ns-row", ns_idx))
                                .flex()
                                .items_center()
                                .gap(px(12.0))
                                .h(px(38.0))
                                .px(px(6.0))
                                .border_b_1()
                                .border_color(theme.border_subtle)
                                .hover(|s| s.bg(theme.bg_hover))
                                .when(has_details, |el| {
                                    el.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.expanded_namespaces.remove(&ns_toggle) {
                                            this.expanded_namespaces.insert(ns_toggle.clone());
                                        }
                                        cx.notify();
                                    }))
                                })
                                .child(
                                    div()
                                        .w(px(20.0))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(has_details, |el| {
                                            el.child(icon_svg(
                                                if is_expanded { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" },
                                                12.0,
                                                theme.icon_muted,
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(160.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .overflow_hidden()
                                        .child(status_dot(health, 8.0, theme))
                                        .child(
                                            div()
                                                .text_size(px(14.0))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(theme.text_default)
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .whitespace_nowrap()
                                                .child(ns.clone()),
                                        ),
                                )
                                .child(div().w(px(124.0)).flex_shrink_0().child(pods_cell))
                                .child(div().w(px(88.0)).flex_shrink_0().child(workloads_cell))
                                .child(div().w(px(96.0)).flex_shrink_0().child(issues_cell))
                                .child(div().w(px(128.0)).flex_shrink_0().child(spark))
                                .child(div().flex_1().min_w(px(180.0)).overflow_hidden().child(summary_cell)),
                        );

                        // Expanded details panel (matching Aptakube's inline expanded namespace issues)
                        if is_expanded && has_details {
                            let mut exp_box = div()
                                .pl(px(38.0))
                                .pr(px(12.0))
                                .py(px(8.0))
                                .bg(theme.bg_card)
                                .border_b_1()
                                .border_color(theme.border_default)
                                .flex()
                                .flex_col()
                                .gap(px(4.0));

                            for (ii, (item, path)) in row.issues.into_iter().take(12).enumerate() {
                                let oa_item = on_action.clone();
                                let ctx_n = item.context.clone();
                                let ns_n = item.namespace.clone();
                                let nm = item.name.clone();
                                let path_s = path.to_string();
                                exp_box = exp_box.child(
                                    div()
                                        .id(("hns-iss", ns_idx * 100 + ii))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .px(px(8.0))
                                        .py(px(5.0))
                                        .rounded(px(4.0))
                                        .hover(|s| s.bg(theme.bg_hover))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_, _, w, cx| {
                                            oa_item(
                                                HealthAction::OpenDetail {
                                                    context: ctx_n.clone(),
                                                    namespace: ns_n.clone(),
                                                    name: nm.clone(),
                                                    path: path_s.clone(),
                                                    subtab: DetailSubTab::Overview,
                                                },
                                                w,
                                                cx,
                                            );
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .min_w_0()
                                                .child(status_dot(item.severity, 6.5, theme))
                                                .child(div().w(px(90.0)).text_size(px(12.0)).text_color(theme.text_subtle).child(item.kind.clone()))
                                                .child(div().text_size(px(13.0)).text_color(theme.brand_400).child(item.name.clone())),
                                        )
                                        .child(status_badge(item.status_text.clone(), item.severity, theme)),
                                );
                            }

                            // Also show recent warning events for this namespace
                            let ns_warns: Vec<&ResourceItem> = self
                                .snapshot
                                .events
                                .iter()
                                .filter(|e| e.namespace.as_deref() == Some(ns.as_str()))
                                .take(5)
                                .collect();
                            for (ei, ev) in ns_warns.into_iter().enumerate() {
                                let reason = ev.columns.get(2).cloned().unwrap_or_default();
                                let obj = ev.columns.get(1).cloned().unwrap_or_default();
                                let msg = ev.columns.get(3).cloned().unwrap_or_default();
                                exp_box = exp_box.child(
                                    div()
                                        .id(("hns-ev", ns_idx * 100 + ei))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .text_size(px(12.0))
                                        .child(status_dot(StatusSeverity::Warning, 6.0, theme))
                                        .child(div().w(px(110.0)).flex_shrink_0().text_color(theme.warning_text).child(reason))
                                        .child(div().w(px(160.0)).flex_shrink_0().overflow_hidden().text_ellipsis().text_color(theme.text_muted).child(obj))
                                        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().text_color(theme.text_subtle).child(msg)),
                                );
                            }

                            tbl = tbl.child(exp_box);
                        }
                    }
                    body = body.child(tbl);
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
            .child(
                div()
                    .id("health-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}
