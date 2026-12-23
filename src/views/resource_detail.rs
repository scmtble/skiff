use crate::k8s::actions::{
    LogEvent, PodFileEntry, apply_yaml, fetch_events_for_object, fetch_pods_matching_selector,
    fetch_single_resource, list_pod_files, read_pod_file, stream_pod_logs, to_clean_yaml,
};
use crate::k8s::contexts::ClusterPool;
use crate::k8s::resources::{
    ResourceItem, ResourceSpec, StatusSeverity, decode_helm_release_secret, find_spec_by_kind,
    format_bytes, format_cpu, parse_cpu_millicores, parse_memory_bytes,
};
use crate::k8s::runtime;
use crate::theme::ThemePalette;
use crate::ui::ansi::parse_ansi_line;
use crate::ui::code_editor::CodeEditor;
use crate::ui::components::{
    btn_danger, btn_ghost, btn_outline, btn_primary, card_container, chip, context_pill,
    empty_state, icon_svg, progress_bar, status_badge, status_dot,
};
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::views::types::DetailSubTab;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use gpui::{ClipboardItem, Context, Entity, Focusable, Subscription, UniformListScrollHandle, div, prelude::*, px, uniform_list};
use serde_json::Value;
use std::collections::HashSet;
use tokio::task::AbortHandle;

pub enum DetailAction {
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
    events: Vec<ResourceItem>,
    revealed_secrets: HashSet<String>,

    // YAML tab state
    yaml_editor: Entity<CodeEditor>,
    yaml_editing: bool,
    yaml_error: Option<String>,
    show_managed_fields: bool,

    // Logs tab state
    log_lines: Vec<String>,
    log_follow: bool,
    log_timestamps: bool,
    log_tail: i64,
    log_filter_input: Entity<TextInput>,
    log_filter: String,
    log_selected_pod: Option<String>,
    log_selected_container: Option<String>,
    log_abort: Option<AbortHandle>,
    log_scroll: UniformListScrollHandle,
    _log_task: Option<gpui::Task<()>>,

    // Files tab state
    files_path: String,
    files_entries: Vec<PodFileEntry>,
    files_preview_name: Option<String>,
    files_preview_content: Option<String>,
    files_error: Option<String>,

    focus_handle: gpui::FocusHandle,
    _sub: Subscription,
    pub theme: ThemePalette,
}

impl Drop for ResourceDetailView {
    fn drop(&mut self) {
        if let Some(h) = self.log_abort.take() {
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
        let log_filter_input = cx.new(|cx| TextInput::new("Filter logs…", theme, cx));
        let sub = cx.subscribe(&log_filter_input, |this, _, ev: &TextInputEvent, cx| {
            if let TextInputEvent::Changed(v) = ev {
                this.log_filter = v.clone();
                cx.notify();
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
            events: Vec::new(),
            revealed_secrets: HashSet::new(),
            yaml_editor,
            yaml_editing: false,
            yaml_error: None,
            show_managed_fields: false,
            log_lines: Vec::new(),
            log_follow: true,
            log_timestamps: false,
            log_tail: 500,
            log_filter_input,
            log_filter: String::new(),
            log_selected_pod: None,
            log_selected_container: None,
            log_abort: None,
            log_scroll: UniformListScrollHandle::new(),
            _log_task: None,
            files_path: "/".to_string(),
            files_entries: Vec::new(),
            files_preview_name: None,
            files_preview_content: None,
            files_error: None,
            focus_handle: cx.focus_handle(),
            _sub: sub,
            theme,
        };
        view.refresh(cx);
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
        self.loading = true;
        self.error = None;
        cx.notify();

        let pool = self.pool.clone();
        let ctx = self.context.clone();
        let ns = self.namespace.clone();
        let name = self.name.clone();
        let spec = self.spec.clone();
        let (tx, rx) = async_channel::bounded(1);

        runtime::spawn(async move {
            let res = fetch_single_resource(&pool, &ctx, &spec, ns.as_deref(), &name).await;
            match res {
                Ok(raw) => {
                    let item = ResourceItem::from_json(&ctx, &spec, raw.clone());
                    let events = fetch_events_for_object(&pool, &ctx, ns.as_deref(), &name)
                        .await
                        .unwrap_or_default();
                    let mut related = Vec::new();
                    if let Some(ns_str) = ns.as_deref() {
                        if matches!(spec.kind.as_str(), "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Job") {
                            if let Some(sel) = raw.pointer("/spec/selector/matchLabels").and_then(|v| v.as_object()) {
                                let qs = sel
                                    .iter()
                                    .filter_map(|(k, v)| Some(format!("{k}={}", v.as_str()?)))
                                    .collect::<Vec<_>>()
                                    .join(",");
                                if !qs.is_empty() {
                                    related = fetch_pods_matching_selector(&pool, &ctx, ns_str, &qs)
                                        .await
                                        .unwrap_or_default();
                                }
                            }
                        } else if spec.kind == "Service" {
                            if let Some(sel) = raw.pointer("/spec/selector").and_then(|v| v.as_object()) {
                                let qs = sel
                                    .iter()
                                    .filter_map(|(k, v)| Some(format!("{k}={}", v.as_str()?)))
                                    .collect::<Vec<_>>()
                                    .join(",");
                                if !qs.is_empty() {
                                    related = fetch_pods_matching_selector(&pool, &ctx, ns_str, &qs)
                                        .await
                                        .unwrap_or_default();
                                }
                            }
                        }
                    }
                    let _ = tx.send(Ok((raw, item, events, related))).await;
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string())).await;
                }
            }
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    this.loading = false;
                    match res {
                        Ok((raw, item, events, related)) => {
                            this.raw = Some(raw.clone());
                            this.item = Some(item);
                            this.events = events;
                            this.related_pods = related;
                            this.sync_yaml_editor(cx);

                            if this.subtab == DetailSubTab::Logs {
                                this.start_logs(cx);
                            } else if this.subtab == DetailSubTab::Files {
                                this.load_files(this.files_path.clone(), cx);
                            }
                        }
                        Err(e) => {
                            this.error = Some(e);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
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

    fn start_logs(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.log_abort.take() {
            h.abort();
        }
        self.log_lines.clear();
        let (Some(pod_name), ctrs) = self.active_pod_and_containers() else {
            self.log_lines.push("No pod found to stream logs from.".to_string());
            cx.notify();
            return;
        };
        let Some(ns) = self.namespace.clone() else {
            return;
        };
        let container = self
            .log_selected_container
            .clone()
            .or_else(|| ctrs.first().cloned());
        self.log_selected_pod = Some(pod_name.clone());
        self.log_selected_container = container.clone();

        let (tx, rx) = async_channel::unbounded();
        self.log_abort = Some(stream_pod_logs(
            self.pool.clone(),
            self.context.clone(),
            ns,
            pod_name,
            container,
            self.log_tail,
            self.log_timestamps,
            self.log_follow,
            tx,
        ));

        self._log_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(ev) = rx.recv().await {
                let res = this.update(cx, |this, cx| {
                    match ev {
                        LogEvent::Line(l) => {
                            if this.log_lines.len() >= 10000 {
                                this.log_lines.drain(0..2000);
                            }
                            this.log_lines.push(l);
                            if this.log_follow && !this.log_lines.is_empty() {
                                this.log_scroll.scroll_to_item(this.log_lines.len() - 1, gpui::ScrollStrategy::Bottom);
                            }
                        }
                        LogEvent::Error(e) => {
                            this.log_lines.push(format!("[error] {e}"));
                        }
                        LogEvent::Ended => {}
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
        if self.spec.kind != "Pod" {
            return;
        }
        let Some(ns) = self.namespace.clone() else {
            return;
        };
        let (_, ctrs) = self.active_pod_and_containers();
        let ctr = self.log_selected_container.clone().or_else(|| ctrs.first().cloned());
        self.files_path = path.clone();
        self.files_error = None;
        self.files_preview_name = None;
        self.files_preview_content = None;
        let ctx = self.context.clone();
        let pod = self.name.clone();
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
        let (_, ctrs) = self.active_pod_and_containers();
        let ctr = self.log_selected_container.clone().or_else(|| ctrs.first().cloned());
        let ctx = self.context.clone();
        let pod = self.name.clone();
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
        log_font_size: f32,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let status_text = self.item.as_ref().map(|i| i.status_text.clone()).unwrap_or_else(|| "Loading".to_string());
        let severity = self.item.as_ref().map(|i| i.severity).unwrap_or(StatusSeverity::Neutral);

        // Action buttons
        let mut actions = div().flex().items_center().gap(px(6.0)).flex_shrink_0();
        if self.spec.kind == "Pod" {
            if let Some(ns) = self.namespace.clone() {
                let oa_sh = on_action.clone();
                let (c, p, ctr) = (self.context.clone(), self.name.clone(), self.log_selected_container.clone());
                actions = actions.child(
                    btn_outline("det-shell", "Shell", theme)
                        .h(px(26.0))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa_sh(
                                DetailAction::OpenShell {
                                    context: c.clone(),
                                    namespace: ns.clone(),
                                    pod: p.clone(),
                                    container: ctr.clone(),
                                },
                                window,
                                cx,
                            );
                        })),
                );
            }
        }
        if self.spec.kind == "Node" {
            let unsched = self.raw.as_ref().and_then(|r| r.pointer("/spec/unschedulable")).and_then(|v| v.as_bool()).unwrap_or(false);
            let oa_cd = on_action.clone();
            let (c, n) = (self.context.clone(), self.name.clone());
            actions = actions.child(
                btn_outline("det-cordon", if unsched { "Uncordon" } else { "Cordon" }, theme)
                    .h(px(26.0))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        oa_cd(DetailAction::ToggleCordon { context: c.clone(), name: n.clone(), unschedulable: !unsched }, window, cx);
                    })),
            );
            let oa_ns = on_action.clone();
            let (c2, n2) = (self.context.clone(), self.name.clone());
            actions = actions.child(
                btn_outline("det-node-shell", "Shell", theme)
                    .h(px(26.0))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        oa_ns(DetailAction::OpenNodeShell { context: c2.clone(), node: n2.clone() }, window, cx);
                    })),
            );
        }
        if self.spec.supports_scale() {
            if let Some(ns) = self.namespace.clone() {
                let reps = self.raw.as_ref().and_then(|r| r.pointer("/spec/replicas")).and_then(|v| v.as_i64()).unwrap_or(1) as i32;
                let oa_sc = on_action.clone();
                let (c, nm, sp) = (self.context.clone(), self.name.clone(), self.spec.clone());
                actions = actions.child(
                    btn_outline("det-scale", "Scale", theme)
                        .h(px(26.0))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa_sc(DetailAction::Scale { context: c.clone(), namespace: ns.clone(), spec: sp.clone(), name: nm.clone(), replicas: reps }, window, cx);
                        })),
                );
            }
        }
        if self.spec.supports_restart() {
            if let Some(ns) = self.namespace.clone() {
                let oa_rs = on_action.clone();
                let (c, nm, sp) = (self.context.clone(), self.name.clone(), self.spec.clone());
                actions = actions.child(
                    btn_outline("det-restart", "Restart", theme)
                        .h(px(26.0))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa_rs(DetailAction::Restart { context: c.clone(), namespace: ns.clone(), spec: sp.clone(), name: nm.clone() }, window, cx);
                        })),
                );
            }
        }
        if self.spec.kind == "CronJob" {
            if let Some(ns) = self.namespace.clone() {
                let oa_tr = on_action.clone();
                let (c, nm) = (self.context.clone(), self.name.clone());
                actions = actions.child(
                    btn_outline("det-trigger", "Trigger Job", theme)
                        .h(px(26.0))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa_tr(DetailAction::TriggerCronJob { context: c.clone(), namespace: ns.clone(), name: nm.clone() }, window, cx);
                        })),
                );
            }
        }
        actions = actions.child(
            btn_ghost("det-refresh", theme)
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                .child(icon_svg("icons/refresh.svg", 13.0, theme.icon_default)),
        );
        if !self.spec.is_helm_virtual {
            let oa_del = on_action.clone();
            let (c, ns, nm, sp) = (self.context.clone(), self.namespace.clone(), self.name.clone(), self.spec.clone());
            actions = actions.child(
                btn_danger("det-delete", "Delete", theme)
                    .h(px(26.0))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        oa_del(DetailAction::Delete { context: c.clone(), namespace: ns.clone(), spec: sp.clone(), name: nm.clone() }, window, cx);
                    })),
            );
        }

        // Header (compact padding)
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .px(px(14.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .min_w_0()
                    .child(chip(self.spec.kind.clone(), theme))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_strong)
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(self.name.clone()),
                    )
                    .child(context_pill(&self.context, None, theme))
                    .when_some(self.namespace.clone(), |el, ns| {
                        el.child(div().text_size(px(11.5)).text_color(theme.text_subtle).child(ns))
                    })
                    .child(status_badge(status_text, severity, theme)),
            )
            .child(actions);

        // Sub-tab strip
        let mut tabs = vec![(DetailSubTab::Overview, "Overview")];
        if self.spec.supports_logs() {
            tabs.push((DetailSubTab::Logs, "Logs"));
        }
        if self.spec.kind == "Pod" {
            tabs.push((DetailSubTab::Files, "Files"));
        }
        tabs.push((DetailSubTab::Yaml, "YAML"));
        tabs.push((DetailSubTab::Events, "Events"));

        let mut tab_strip = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .px(px(20.0))
            .h(px(36.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex_shrink_0();

        for &(st, label) in &tabs {
            let active = self.subtab == st;
            tab_strip = tab_strip.child(
                div()
                    .id(gpui::SharedString::from(format!("det-tab-{label}")))
                    .h_full()
                    .flex()
                    .items_center()
                    .px(px(10.0))
                    .border_b_2()
                    .border_color(if active { theme.text_default } else { theme.transparent() })
                    .text_size(px(12.5))
                    .font_weight(if active { gpui::FontWeight::MEDIUM } else { gpui::FontWeight::NORMAL })
                    .text_color(if active { theme.text_default } else { theme.text_subtle })
                    .hover(|s| s.text_color(theme.text_muted))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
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
        }

        let content = if let Some(ref err) = self.error {
            empty_state("icons/kubernetes.svg", "Failed to load resource", err.clone(), theme).into_any_element()
        } else if self.loading && self.raw.is_none() {
            div().p(px(24.0)).text_size(px(12.5)).text_color(theme.text_subtle).child("Loading resource…").into_any_element()
        } else {
            match self.subtab {
                DetailSubTab::Overview => self.render_overview(theme, on_action, cx).into_any_element(),
                DetailSubTab::Logs => self.render_logs(log_font_size, theme, cx).into_any_element(),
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
            .bg(theme.bg_default)
            .track_focus(&self.focus_handle)
            .on_mouse_down(gpui::MouseButton::Left, move |_, w, cx| {
                w.focus(&fh_click, cx);
            })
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
                        this.subtab = DetailSubTab::Yaml;
                        cx.notify();
                    }
                    "l" if this.spec.supports_logs() => {
                        this.subtab = DetailSubTab::Logs;
                        this.start_logs(cx);
                        cx.notify();
                    }
                    "left" => {
                        if let Some(pos) = tab_order_k.iter().position(|t| *t == this.subtab) {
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
            .child(div().flex_1().min_h_0().child(content))
    }

    fn render_overview(
        &mut self,
        theme: &ThemePalette,
        on_action: impl Fn(DetailAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut scroll = div()
            .id("det-overview-scroll")
            .size_full()
            .overflow_y_scroll()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(16.0));

        let Some(raw) = self.raw.clone() else {
            return scroll;
        };
        let Some(item) = self.item.clone() else {
            return scroll;
        };

        // Metadata card
        let mut meta_grid = div().flex().flex_wrap().gap(px(16.0));
        meta_grid = meta_grid
            .child(meta_field("Name", item.name.clone(), true, theme))
            .when_some(item.namespace.clone(), |el, ns| el.child(meta_field("Namespace", ns, false, theme)))
            .child(meta_field("API Version", item.api_version.clone(), true, theme))
            .child(meta_field("UID", item.uid.clone(), true, theme))
            .when_some(item.created_at, |el, dt| {
                el.child(meta_field("Created", dt.format("%Y-%m-%d %H:%M:%S UTC").to_string(), true, theme))
            });

        let mut meta_card = card_container(theme)
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_title("Metadata", theme))
            .child(meta_grid);

        if !item.owner_refs.is_empty() {
            let mut owners = div().flex().flex_wrap().gap(px(6.0)).items_center();
            for oref in &item.owner_refs {
                let oa = on_action.clone();
                let ctx = self.context.clone();
                let ns = self.namespace.clone();
                let kind = oref.kind.clone();
                let api_v = oref.api_version.clone();
                let name = oref.name.clone();
                let name_label = name.clone();
                if let Some(sp) = find_spec_by_kind(&api_v, &kind, &[]) {
                    owners = owners.child(
                        div()
                            .id(gpui::SharedString::from(format!("owner-{name}")))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(theme.brand_subtle)
                            .border_1()
                            .border_color(theme.brand_800)
                            .text_color(theme.brand_400)
                            .text_size(px(11.5))
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, window, cx| {
                                oa(
                                    DetailAction::OpenRelated {
                                        context: ctx.clone(),
                                        namespace: ns.clone(),
                                        name: name.clone(),
                                        spec: sp.clone(),
                                    },
                                    window,
                                    cx,
                                );
                            }))
                            .child(format!("{kind}/{name_label}")),
                    );
                } else {
                    owners = owners.child(chip(format!("{kind}/{name}"), theme));
                }
            }
            meta_card = meta_card.child(
                div().flex().flex_col().gap(px(4.0))
                    .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Controlled By"))
                    .child(owners),
            );
        }

        if !item.labels.is_empty() {
            meta_card = meta_card.child(
                div().flex().flex_col().gap(px(4.0))
                    .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Labels"))
                    .child(
                        div().flex().flex_wrap().gap(px(5.0)).children(
                            item.labels.iter().map(|(k, v)| chip(format!("{k}={v}"), theme)),
                        ),
                    ),
            );
        }
        scroll = scroll.child(meta_card);

        // Kind-specific sections
        match self.spec.kind.as_str() {
            "Pod" => {
                let node_name = raw.pointer("/spec/nodeName").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let pod_ip = raw.pointer("/status/podIP").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let host_ip = raw.pointer("/status/hostIP").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let qos = raw.pointer("/status/qosClass").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let sa = raw.pointer("/spec/serviceAccountName").and_then(|v| v.as_str()).unwrap_or("-").to_string();

                scroll = scroll.child(
                    card_container(theme)
                        .p(px(14.0))
                        .flex()
                        .flex_wrap()
                        .gap(px(20.0))
                        .child(meta_field("Node", node_name, true, theme))
                        .child(meta_field("Pod IP", pod_ip, true, theme))
                        .child(meta_field("Host IP", host_ip, true, theme))
                        .child(meta_field("QoS Class", qos, false, theme))
                        .child(meta_field("Service Account", sa, true, theme)),
                );

                // Containers cards
                if let Some(cs) = raw.pointer("/spec/containers").and_then(|v| v.as_array()) {
                    let c_statuses = raw.pointer("/status/containerStatuses").and_then(|v| v.as_array());
                    for (idx, c) in cs.iter().enumerate() {
                        let cname = c.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let image = c.get("image").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                        let st = c_statuses.and_then(|arr| arr.iter().find(|s| s.get("name").and_then(|v| v.as_str()) == Some(&cname)));
                        let ready = st.and_then(|s| s.get("ready")).and_then(|v| v.as_bool()).unwrap_or(false);
                        let restarts = st.and_then(|s| s.get("restartCount")).and_then(|v| v.as_i64()).unwrap_or(0);
                        let cpu_req = c.pointer("/resources/requests/cpu").and_then(|v| v.as_str()).unwrap_or("-");
                        let cpu_lim = c.pointer("/resources/limits/cpu").and_then(|v| v.as_str()).unwrap_or("-");
                        let mem_req = c.pointer("/resources/requests/memory").and_then(|v| v.as_str()).unwrap_or("-");
                        let mem_lim = c.pointer("/resources/limits/memory").and_then(|v| v.as_str()).unwrap_or("-");

                        let mut card = card_container(theme)
                            .p(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(status_dot(if ready { StatusSeverity::Healthy } else { StatusSeverity::Warning }, 8.0, theme))
                                            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(cname.clone()))
                                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child(format!("restarts: {restarts}"))),
                                    )
                                    .child(
                                        div().flex().items_center().gap(px(6.0)).child({
                                            let oa_sh = on_action.clone();
                                            let ctx = self.context.clone();
                                            let ns = self.namespace.clone().unwrap_or_default();
                                            let pod = self.name.clone();
                                            let cn = cname.clone();
                                            btn_outline(gpui::SharedString::from(format!("ctr-sh-{idx}")), "Shell", theme)
                                                .h(px(24.0))
                                                .on_click(cx.listener(move |_, _, window, cx| {
                                                    oa_sh(
                                                        DetailAction::OpenShell {
                                                            context: ctx.clone(),
                                                            namespace: ns.clone(),
                                                            pod: pod.clone(),
                                                            container: Some(cn.clone()),
                                                        },
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                        }),
                                    ),
                            )
                            .child(meta_field("Image", image, true, theme))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(24.0))
                                    .child(meta_field("CPU Req / Lim", format!("{cpu_req} / {cpu_lim}"), true, theme))
                                    .child(meta_field("Memory Req / Lim", format!("{mem_req} / {mem_lim}"), true, theme)),
                            );

                        // Ports with 1-click Forward button
                        if let Some(ports) = c.get("ports").and_then(|v| v.as_array()) {
                            if !ports.is_empty() {
                                let mut port_row = div().flex().flex_wrap().gap(px(8.0));
                                for (pidx, p) in ports.iter().enumerate() {
                                    if let Some(cp) = p.get("containerPort").and_then(|v| v.as_u64()) {
                                        let proto = p.get("protocol").and_then(|v| v.as_str()).unwrap_or("TCP");
                                        let oa_pf = on_action.clone();
                                        let (ctx, ns, nm) = (self.context.clone(), self.namespace.clone().unwrap_or_default(), self.name.clone());
                                        port_row = port_row.child(
                                            btn_outline(gpui::SharedString::from(format!("pf-p-{idx}-{pidx}")), format!("Forward :{cp}/{proto}"), theme)
                                                .h(px(24.0))
                                                .on_click(cx.listener(move |_, _, window, cx| {
                                                    oa_pf(
                                                        DetailAction::OpenPortForward {
                                                            context: ctx.clone(),
                                                            namespace: ns.clone(),
                                                            kind: "Pod".to_string(),
                                                            name: nm.clone(),
                                                            port: cp as u16,
                                                        },
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        );
                                    }
                                }
                                card = card.child(port_row);
                            }
                        }

                        scroll = scroll.child(card);
                    }
                }
            }
            "Service" => {
                let svc_type = raw.pointer("/spec/type").and_then(|v| v.as_str()).unwrap_or("ClusterIP").to_string();
                let cip = raw.pointer("/spec/clusterIP").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let mut svc_card = card_container(theme)
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(section_title("Service Spec", theme))
                    .child(
                        div().flex().gap(px(24.0))
                            .child(meta_field("Type", svc_type, false, theme))
                            .child(meta_field("Cluster IP", cip, true, theme)),
                    );

                if let Some(ports) = raw.pointer("/spec/ports").and_then(|v| v.as_array()) {
                    let mut prow = div().flex().flex_wrap().gap(px(8.0));
                    for (i, p) in ports.iter().enumerate() {
                        if let Some(port) = p.get("port").and_then(|v| v.as_u64()) {
                            let proto = p.get("protocol").and_then(|v| v.as_str()).unwrap_or("TCP");
                            let oa_pf = on_action.clone();
                            let (ctx, ns, nm) = (self.context.clone(), self.namespace.clone().unwrap_or_default(), self.name.clone());
                            prow = prow.child(
                                btn_outline(gpui::SharedString::from(format!("svc-pf-{i}")), format!("Forward :{port}/{proto}"), theme)
                                    .h(px(26.0))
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
                            );
                        }
                    }
                    svc_card = svc_card.child(prow);
                }
                scroll = scroll.child(svc_card);
            }
            "Secret" => {
                if let Some(data) = raw.get("data").and_then(|v| v.as_object()) {
                    let mut sec_card = card_container(theme)
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(section_title(&format!("Secret Data ({})", data.len()), theme));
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
                        sec_card = sec_card.child(
                            div()
                                .p(px(10.0))
                                .rounded(px(6.0))
                                .bg(theme.bg_default)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(div().text_size(px(12.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.brand_400).font_family(crate::theme::MONO_FONT).child(k.clone()))
                                        .child(
                                            div().flex().gap(px(6.0))
                                                .child(
                                                    btn_ghost(gpui::SharedString::from(format!("sec-rev-{k}")), theme)
                                                        .text_size(px(11.0))
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if !this.revealed_secrets.remove(&k_toggle) {
                                                                this.revealed_secrets.insert(k_toggle.clone());
                                                            }
                                                            cx.notify();
                                                        }))
                                                        .child(if revealed { "Hide" } else { "Reveal" }),
                                                )
                                                .child(
                                                    btn_ghost(gpui::SharedString::from(format!("sec-cpy-{k}")), theme)
                                                        .text_size(px(11.0))
                                                        .on_click(cx.listener(move |_, _, window, cx| {
                                                            cx.write_to_clipboard(ClipboardItem::new_string(decoded.clone()));
                                                            oa_copy(DetailAction::Toast { title: format!("Copied {k_copy}"), message: None, is_error: false }, window, cx);
                                                        }))
                                                        .child("Copy"),
                                                ),
                                        ),
                                )
                                .child(div().font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_muted).child(display_val)),
                        );
                    }
                    scroll = scroll.child(sec_card);
                }
            }
            "ConfigMap" => {
                if let Some(data) = raw.get("data").and_then(|v| v.as_object()) {
                    let mut cm_card = card_container(theme)
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(section_title(&format!("Data ({})", data.len()), theme));
                    for (k, v) in data {
                        let val_str = v.as_str().unwrap_or("").to_string();
                        let val_cpy = val_str.clone();
                        let k_cpy = k.clone();
                        let oa_copy = on_action.clone();
                        cm_card = cm_card.child(
                            div()
                                .p(px(10.0))
                                .rounded(px(6.0))
                                .bg(theme.bg_default)
                                .border_1()
                                .border_color(theme.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(div().text_size(px(12.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.brand_400).font_family(crate::theme::MONO_FONT).child(k.clone()))
                                        .child(
                                            btn_ghost(gpui::SharedString::from(format!("cm-cpy-{k}")), theme)
                                                .text_size(px(11.0))
                                                .on_click(cx.listener(move |_, _, window, cx| {
                                                    cx.write_to_clipboard(ClipboardItem::new_string(val_cpy.clone()));
                                                    oa_copy(DetailAction::Toast { title: format!("Copied {k_cpy}"), message: None, is_error: false }, window, cx);
                                                }))
                                                .child("Copy"),
                                        ),
                                )
                                .child(div().font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_muted).child(val_str)),
                        );
                    }
                    scroll = scroll.child(cm_card);
                }
            }
            "Node" => {
                let info = raw.pointer("/status/nodeInfo");
                let os_img = info.and_then(|i| i.get("osImage")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let kernel = info.and_then(|i| i.get("kernelVersion")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let runtime_v = info.and_then(|i| i.get("containerRuntimeVersion")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let kubelet = info.and_then(|i| i.get("kubeletVersion")).and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let cpu_cap = raw.pointer("/status/capacity/cpu").and_then(|v| v.as_str()).and_then(parse_cpu_millicores).unwrap_or(0.0);
                let mem_cap = raw.pointer("/status/capacity/memory").and_then(|v| v.as_str()).and_then(parse_memory_bytes).unwrap_or(0);
                let cpu_alloc = raw.pointer("/status/allocatable/cpu").and_then(|v| v.as_str()).and_then(parse_cpu_millicores).unwrap_or(0.0);
                let mem_alloc = raw.pointer("/status/allocatable/memory").and_then(|v| v.as_str()).and_then(parse_memory_bytes).unwrap_or(0);

                scroll = scroll.child(
                    card_container(theme)
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(section_title("Node Info", theme))
                        .child(
                            div().flex().flex_wrap().gap(px(20.0))
                                .child(meta_field("OS Image", os_img, false, theme))
                                .child(meta_field("Kernel", kernel, true, theme))
                                .child(meta_field("Kubelet", kubelet, true, theme))
                                .child(meta_field("Runtime", runtime_v, true, theme)),
                        )
                        .child(progress_bar((cpu_alloc / cpu_cap.max(1.0)) as f32, theme.dataviz_cpu, theme))
                        .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child(format!("CPU Allocatable {} / Capacity {}", format_cpu(cpu_alloc), format_cpu(cpu_cap))))
                        .child(progress_bar((mem_alloc as f64 / mem_cap.max(1) as f64) as f32, theme.dataviz_memory, theme))
                        .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child(format!("Memory Allocatable {} / Capacity {}", format_bytes(mem_alloc), format_bytes(mem_cap)))),
                );
            }
            "Release" if self.spec.is_helm_virtual => {
                if let Some(info) = decode_helm_release_secret(&raw) {
                    scroll = scroll.child(
                        card_container(theme)
                            .p(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(section_title("Helm Release", theme))
                            .child(
                                div().flex().flex_wrap().gap(px(20.0))
                                    .child(meta_field("Chart", format!("{}-{}", info.chart_name, info.chart_version), true, theme))
                                    .child(meta_field("App Version", info.app_version, true, theme))
                                    .child(meta_field("Revision", info.version.to_string(), true, theme))
                                    .child(meta_field("Status", info.status, false, theme)),
                            )
                            .when(!info.notes.is_empty(), |el| {
                                el.child(
                                    div()
                                        .p(px(10.0))
                                        .rounded(px(6.0))
                                        .bg(theme.bg_default)
                                        .border_1()
                                        .border_color(theme.border_subtle)
                                        .font_family(crate::theme::MONO_FONT)
                                        .text_size(px(11.5))
                                        .text_color(theme.text_muted)
                                        .child(info.notes),
                                )
                            }),
                    );
                }
            }
            _ => {}
        }

        // Owned / Related Pods table (Deployment, StatefulSet, DaemonSet, ReplicaSet, Job, Service)
        if !self.related_pods.is_empty() {
            let mut pods_card = card_container(theme)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(10.0))
                        .border_b_1()
                        .border_color(theme.border_card)
                        .child(section_title(&format!("Pods ({})", self.related_pods.len()), theme)),
                );
            let pod_spec = find_spec_by_kind("v1", "Pod", &[]).unwrap();
            for (i, pod) in self.related_pods.iter().enumerate() {
                let oa = on_action.clone();
                let (c, ns, nm, sp) = (pod.context.clone(), pod.namespace.clone(), pod.name.clone(), pod_spec.clone());
                pods_card = pods_card.child(
                    div()
                        .id(("rel-pod", i))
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
                        .child(
                            div().flex().items_center().gap(px(8.0))
                                .child(status_dot(pod.severity, 7.0, theme))
                                .child(div().text_size(px(12.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(pod.name.clone())),
                        )
                        .child(
                            div().flex().items_center().gap(px(12.0))
                                .child(div().text_size(px(11.0)).font_family(crate::theme::MONO_FONT).text_color(theme.text_subtle).child(format!("{} restarts", pod.restarts)))
                                .child(status_badge(pod.status_text.clone(), pod.severity, theme)),
                        ),
                );
            }
            scroll = scroll.child(pods_card);
        }

        scroll
    }

    fn render_logs(&mut self, log_font_size: f32, theme: &ThemePalette, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, ctrs) = self.active_pod_and_containers();
        let line_h = (log_font_size * 1.48).max(16.0);
        let filter_q = self.log_filter.trim().to_lowercase();
        let visible_lines: Vec<String> = self
            .log_lines
            .iter()
            .filter(|l| filter_q.is_empty() || l.to_lowercase().contains(&filter_q))
            .cloned()
            .collect();
        let count = visible_lines.len();
        let theme_copy = *theme;

        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .w(px(220.0))
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .bg(theme.bg_card)
                            .border_1()
                            .border_color(theme.border_default)
                            .child(icon_svg("icons/search.svg", 12.0, theme.icon_muted))
                            .child(div().flex_1().min_w_0().child(self.log_filter_input.clone())),
                    )
                    .when(ctrs.len() > 1, |el| {
                        let mut row = div().flex().gap(px(4.0));
                        for c in ctrs {
                            let is_sel = self.log_selected_container.as_deref() == Some(c.as_str());
                            let cc = c.clone();
                            row = row.child(
                                div()
                                    .id(gpui::SharedString::from(format!("log-ctr-{c}")))
                                    .px(px(7.0))
                                    .py(px(2.5))
                                    .rounded(px(4.0))
                                    .bg(if is_sel { theme.brand_subtle } else { theme.bg_muted })
                                    .text_color(if is_sel { theme.brand_400 } else { theme.text_muted })
                                    .text_size(px(11.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.log_selected_container = Some(cc.clone());
                                        this.start_logs(cx);
                                    }))
                                    .child(c),
                            );
                        }
                        el.child(row)
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        btn_outline("log-follow", if self.log_follow { "Following" } else { "Paused" }, theme)
                            .h(px(26.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_follow = !this.log_follow;
                                this.start_logs(cx);
                            })),
                    )
                    .child(
                        btn_outline("log-ts", if self.log_timestamps { "Timestamps On" } else { "Timestamps Off" }, theme)
                            .h(px(26.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_timestamps = !this.log_timestamps;
                                this.start_logs(cx);
                            })),
                    )
                    .child(
                        btn_ghost("log-clear", theme)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_lines.clear();
                                cx.notify();
                            }))
                            .child("Clear"),
                    ),
            );

        let lines_arc = std::sync::Arc::new(visible_lines);
        let log_body = if count == 0 {
            div()
                .flex_1()
                .p(px(20.0))
                .bg(theme.terminal_bg)
                .font_family(crate::theme::MONO_FONT)
                .text_size(px(log_font_size))
                .text_color(theme.text_placeholder)
                .child("Waiting for log output…")
                .into_any_element()
        } else {
            uniform_list("pod-logs-uniform", count, move |range, _window, _cx| {
                let mut rows = Vec::with_capacity(range.len());
                for idx in range {
                    let line = &lines_arc[idx];
                    let spans = parse_ansi_line(line, &theme_copy);
                    let mut row = div()
                        .flex()
                        .items_center()
                        .h(px(line_h))
                        .px(px(12.0))
                        .whitespace_nowrap()
                        .font_family(crate::theme::MONO_FONT)
                        .text_size(px(log_font_size));
                    for sp in spans {
                        let mut s = div().text_color(sp.color.unwrap_or(theme_copy.terminal_fg));
                        if sp.bold {
                            s = s.font_weight(gpui::FontWeight::BOLD);
                        }
                        row = row.child(s.child(sp.text));
                    }
                    rows.push(row);
                }
                rows
            })
            .flex_1()
            .min_h_0()
            .bg(theme.terminal_bg)
            .track_scroll(&self.log_scroll)
            .into_any_element()
        };

        div().flex().flex_col().size_full().child(toolbar).child(log_body)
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
                                .h(px(24.0))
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
                            .h(px(26.0))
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
                                .h(px(26.0))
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
                                .h(px(26.0))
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
            .overflow_y_scroll()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(8.0));

        if self.events.is_empty() {
            return scroll.child(empty_state(
                "icons/activity.svg",
                "No events found",
                "No Kubernetes events are recorded for this resource.",
                theme,
            ));
        }

        let mut card = card_container(theme).flex().flex_col().overflow_hidden();
        for (i, ev) in self.events.iter().enumerate() {
            let reason = ev.columns.get(1).cloned().unwrap_or_default();
            let msg = ev.columns.get(4).cloned().unwrap_or_default();
            let count = ev.columns.get(5).cloned().unwrap_or_default();
            let age = ev.columns.get(6).cloned().unwrap_or_default();
            card = card.child(
                div()
                    .id(("det-ev", i))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .text_size(px(12.0))
                    .child(status_badge(ev.status_text.clone(), ev.severity, theme))
                    .child(div().w(px(130.0)).flex_shrink_0().font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(reason))
                    .child(div().flex_1().min_w_0().text_color(theme.text_muted).child(msg))
                    .child(div().w(px(40.0)).text_right().font_family(crate::theme::MONO_FONT).text_size(px(11.0)).text_color(theme.text_subtle).child(format!("×{count}")))
                    .child(div().w(px(50.0)).text_right().font_family(crate::theme::MONO_FONT).text_size(px(11.0)).text_color(theme.text_placeholder).child(age)),
            );
        }
        scroll = scroll.child(card);
        scroll
    }
}

fn section_title(title: &str, theme: &ThemePalette) -> gpui::Div {
    div()
        .text_size(px(13.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_strong)
        .child(title.to_string())
}

fn meta_field(label: &str, value: String, mono: bool, theme: &ThemePalette) -> gpui::Div {
    let mut v = div().text_size(px(12.0)).text_color(theme.text_default);
    if mono {
        v = v.font_family(crate::theme::MONO_FONT).text_size(px(11.5));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child(label.to_string()))
        .child(v.child(value))
}
