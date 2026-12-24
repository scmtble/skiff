use crate::assets::Assets;
use crate::k8s::actions::{apply_yaml, delete_resource, drain_node, helm_rollback, helm_uninstall, restart_rollout, scale_resource, set_cronjob_suspend, set_node_unschedulable, trigger_cronjob, trigger_reconcile};
use crate::k8s::contexts::{ClusterPool, KubeContextInfo, load_contexts_with_duplicates};
use crate::k8s::portforward::PortForwardManager;
use crate::k8s::resources::{CrdSpec, ResourceSpec, find_spec_by_path};
use crate::k8s::runtime;
use crate::k8s::terminal::TerminalTarget;
use crate::k8s::watcher::{fetch_crds, fetch_namespaces, fetch_resource_list};
use crate::preferences::{Preferences, StartupBehaviour, TableSortPref, WindowBoundsState, Workspace};
use crate::theme::{ThemeMode, ThemePalette};
use crate::ui::components::icon_svg;
use crate::ui::text_input::{TextInputEvent, register_input_keybindings};
use crate::views::compare::{CompareAction, CompareView};
use crate::views::explorer::{SidebarAction, SidebarState, render_explorer_shell};
use crate::views::health::{HealthAction, HealthView};
use crate::views::home::{HomeAction, HomeView};
use crate::views::modals::{ModalAction, ModalState, command_palette_entries, filtered_scoped_items, render_modal_overlay};
use crate::views::resource_detail::{DetailAction, ResourceDetailView};
use crate::views::resource_list::{ListAction, ResourceListView};
use crate::views::resources_overview::{ResourcesAction, ResourcesOverviewView};
use crate::updater::{
    self, RELEASES_PAGE_URL, UpdateProgress, UpdateState,
};
use crate::views::terminal_dock::{TerminalDock, TerminalDockEvent};
use crate::views::types::{
    ActiveModal, DeleteTarget, DetailSubTab, PendingConfirmAction, Route, SettingsTab, TabContent,
    Toast, ToastKind, YAML_TEMPLATES,
};
use gpui::{
    Animation, AnimationExt, App, Bounds, Context, Entity, Focusable, KeyBinding, KeyDownEvent,
    Menu, MenuItem, MouseButton, Subscription, TitlebarOptions, Window, WindowBounds,
    WindowOptions, actions, div, ease_out_quint, point, prelude::*, px, size,
};
use gpui_platform::application;
use std::time::{Duration, Instant};

actions!(
    skiff_app,
    [
        NewWindow,
        OpenCommandPalette,
        OpenCreateResource,
        DuplicateTab,
        CloseTab,
        NextTab,
        PrevTab,
        TabBack,
        TabForward,
        GoHomeAction,
        FocusSearch,
        RefreshActive,
        ToggleTerminal,
        OpenSettings,
        OpenShortcuts,
        CheckForUpdatesAction,
        SwitchTab1,
        SwitchTab2,
        SwitchTab3,
        SwitchTab4,
        SwitchTab5,
        SwitchTab6,
        SwitchTab7,
        SwitchTab8,
        SwitchTab9,
        QuitApp,
    ]
);

pub struct OpenTab {
    pub history: Vec<TabContent>,
    pub history_idx: usize,
    pub namespaces: Vec<String>,
    pub health: Option<Entity<HealthView>>,
    pub resources: Option<Entity<ResourcesOverviewView>>,
    pub list: Option<Entity<ResourceListView>>,
    pub detail: Option<Entity<ResourceDetailView>>,
    pub compare: Option<Entity<CompareView>>,
}

impl OpenTab {
    fn current_content(&self) -> &TabContent {
        &self.history[self.history_idx]
    }
}

pub struct SkiffApp {
    pub prefs: Preferences,
    contexts: Vec<KubeContextInfo>,
    duplicate_contexts: Vec<String>,
    pool: ClusterPool,
    port_forwards: PortForwardManager,
    route: Route,
    active_contexts: Vec<String>,
    available_namespaces: Vec<String>,
    crds: Vec<CrdSpec>,
    tabs: Vec<OpenTab>,
    active_tab_idx: usize,
    pub sidebar: SidebarState,
    home_view: Entity<HomeView>,
    terminal_dock: Entity<TerminalDock>,
    pub active_modal: Option<ActiveModal>,
    pub modal_state: ModalState,
    update_state: UpdateState,
    toasts: Vec<Toast>,
    pending_g_chord: Option<Instant>,
    theme: ThemePalette,
    focus_handle: gpui::FocusHandle,
    _subs: Vec<Subscription>,
}

impl SkiffApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let prefs = Preferences::load();
        let theme = ThemePalette::for_mode(prefs.theme, window.appearance());
        let (contexts, duplicate_contexts) = load_contexts_with_duplicates(prefs.kubeconfigs.as_deref());
        let pool = ClusterPool::new(&contexts);
        let home_view = cx.new(|cx| HomeView::new(theme, &prefs, cx));
        let terminal_dock = cx.new(|cx| TerminalDock::new(theme, &prefs.terminal, prefs.terminal_height, cx));
        let modal_state = ModalState::new(&prefs, theme, cx);
        let sidebar = SidebarState::new(theme, &prefs, cx);

        let subs = vec![
            cx.observe_window_appearance(window, |this, window, cx| {
                if this.prefs.theme == ThemeMode::Auto {
                    this.refresh_theme(window, cx);
                }
            }),
            cx.observe_window_bounds(window, |this, window, _cx| {
                this.record_window_bounds(window);
            }),
            cx.subscribe_in(&modal_state.cmd_input, window, |this, _, ev: &TextInputEvent, window, cx| {
                match ev {
                    TextInputEvent::Changed(_) => {
                        this.modal_state.cmd_selected_idx = 0;
                        cx.notify();
                    }
                    TextInputEvent::Escaped => {
                        this.active_modal = None;
                        cx.notify();
                    }
                    TextInputEvent::Submitted(_) => {
                        this.execute_selected_command_palette(window, cx);
                    }
                }
            }),
            cx.subscribe(&sidebar.crd_filter_input, |this, _, ev: &TextInputEvent, cx| match ev {
                TextInputEvent::Changed(_) => cx.notify(),
                TextInputEvent::Escaped => {
                    this.sidebar.crd_filter_input.update(cx, |i, cx| i.clear(cx));
                    cx.notify();
                }
                TextInputEvent::Submitted(_) => {}
            }),
            cx.subscribe_in(&modal_state.ws_name_input, window, |this, _, ev: &TextInputEvent, window, cx| {
                match ev {
                    TextInputEvent::Escaped => {
                        this.active_modal = None;
                        cx.notify();
                    }
                    TextInputEvent::Submitted(name) => {
                        let trimmed = name.trim().to_string();
                        if !trimmed.is_empty() {
                            if let Some(ActiveModal::WorkspaceEditor { existing, contexts }) = this.active_modal.clone() {
                                this.handle_modal_action(
                                    ModalAction::SaveWorkspace {
                                        id: existing.map(|w| w.id),
                                        name: trimmed,
                                        contexts,
                                    },
                                    window,
                                    cx,
                                );
                            }
                        }
                    }
                    TextInputEvent::Changed(_) => {}
                }
            }),
            cx.subscribe(&modal_state.pf_local_input, |this, _, ev: &TextInputEvent, cx| {
                if matches!(ev, TextInputEvent::Escaped) {
                    this.active_modal = None;
                    cx.notify();
                }
            }),
            cx.subscribe(&modal_state.log_font_family_input, |this, _, ev: &TextInputEvent, cx| {
                match ev {
                    TextInputEvent::Changed(val) | TextInputEvent::Submitted(val) => {
                        this.prefs.log_viewer.font_family = val.clone();
                        this.prefs.save();
                        cx.notify();
                    }
                    TextInputEvent::Escaped => {
                        this.active_modal = None;
                        cx.notify();
                    }
                }
            }),
            cx.subscribe_in(&modal_state.term_font_family_input, window, |this, _, ev: &TextInputEvent, window, cx| {
                match ev {
                    TextInputEvent::Changed(val) | TextInputEvent::Submitted(val) => {
                        this.prefs.terminal.font_family = val.clone();
                        this.prefs.save();
                        let sz = this.prefs.terminal.font_size;
                        let ff = this.prefs.terminal.font_family.clone();
                        this.terminal_dock.update(cx, |d, cx| d.update_font(sz, ff, window, cx));
                        cx.notify();
                    }
                    TextInputEvent::Escaped => {
                        this.active_modal = None;
                        cx.notify();
                    }
                }
            }),
            cx.subscribe(&modal_state.pf_target_input, |this, _, ev: &TextInputEvent, cx| {
                if matches!(ev, TextInputEvent::Escaped) {
                    this.active_modal = None;
                    cx.notify();
                }
            }),
            cx.subscribe(&terminal_dock, |this, _, ev: &TerminalDockEvent, cx| {
                match ev {
                    TerminalDockEvent::OpenUpdateModal => {
                        this.active_modal = Some(ActiveModal::Update);
                        cx.notify();
                    }
                }
            }),
        ];

        let mut app = Self {
            prefs,
            contexts,
            duplicate_contexts,
            pool,
            port_forwards: PortForwardManager::default(),
            route: Route::Home,
            active_contexts: Vec::new(),
            available_namespaces: Vec::new(),
            crds: Vec::new(),
            tabs: Vec::new(),
            active_tab_idx: 0,
            sidebar,
            home_view,
            terminal_dock,
            active_modal: None,
            modal_state,
            update_state: UpdateState::Idle,
            toasts: Vec::new(),
            pending_g_chord: None,
            theme,
            focus_handle: cx.focus_handle(),
            _subs: subs,
        };

        if app.prefs.startup_behaviour == StartupBehaviour::PreviousContext
            && !app.prefs.last_contexts.is_empty()
        {
            let valid: Vec<String> = app
                .prefs
                .last_contexts
                .iter()
                .filter(|name| app.contexts.iter().any(|c| &c.name == *name))
                .cloned()
                .collect();
            if !valid.is_empty() {
                app.open_contexts(valid, cx);
            }
        }

        if app.prefs.auto_check_updates {
            app.schedule_startup_update_check(cx);
        }

        window.focus(&app.focus_handle, cx);
        app
    }

    fn schedule_startup_update_check(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                this.trigger_update_check(false, cx);
            });
        })
        .detach();
    }

    fn trigger_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(
            self.update_state,
            UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Installing(_)
        ) {
            return;
        }
        self.update_state = UpdateState::Checking;
        cx.notify();

        let feed_url = updater::resolve_feed_url(self.prefs.update_feed_url.as_deref());
        let (tx, rx) = async_channel::bounded(1);
        runtime::spawn(async move {
            let res = updater::check_for_update(&feed_url).await;
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    match res {
                        Ok(Some(info)) => {
                            let is_skipped = !manual
                                && this.prefs.skipped_version.as_deref() == Some(info.version.as_str());
                            if is_skipped {
                                this.update_state = UpdateState::Idle;
                            } else {
                                let ver = info.version.clone();
                                this.update_state = UpdateState::Available(info);
                                this.terminal_dock.update(cx, |d, cx| {
                                    d.available_update_version = Some(ver.clone());
                                    cx.notify();
                                });
                                if manual {
                                    this.active_modal = Some(ActiveModal::Update);
                                } else {
                                    this.toast(
                                        ToastKind::Info,
                                        format!("Update available: v{ver}"),
                                        Some("Click the Update badge at bottom-right to install".into()),
                                        cx,
                                    );
                                }
                            }
                        }
                        Ok(None) => {
                            this.update_state = UpdateState::UpToDate;
                            this.terminal_dock.update(cx, |d, cx| {
                                d.available_update_version = None;
                                cx.notify();
                            });
                            if manual {
                                this.toast(
                                    ToastKind::Success,
                                    format!("Skiff v{} is up to date", updater::CURRENT_VERSION),
                                    None,
                                    cx,
                                );
                            }
                        }
                        Err(e) => {
                            let msg = format!("{e:#}");
                            tracing::warn!("Update check failed: {msg}");
                            if manual {
                                this.update_state = UpdateState::Error(msg.clone());
                                this.toast(ToastKind::Error, "Update check failed", Some(msg), cx);
                            } else {
                                this.update_state = UpdateState::Idle;
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_update_install(&mut self, cx: &mut Context<Self>) {
        let info = match &self.update_state {
            UpdateState::Available(info) => info.clone(),
            _ => return,
        };
        self.update_state = UpdateState::Downloading {
            info: info.clone(),
            downloaded: 0,
            total: None,
        };
        self.active_modal = Some(ActiveModal::Update);
        cx.notify();

        let (tx, rx) = async_channel::unbounded();
        let info_bg = info.clone();
        runtime::spawn(async move {
            match updater::download_and_install(info_bg, tx.clone()).await {
                Ok(()) => {
                    let _ = tx.send(UpdateProgress::Done).await;
                }
                Err(e) => {
                    let _ = tx.send(UpdateProgress::Failed(format!("{e:#}"))).await;
                }
            }
        });

        cx.spawn(async move |this, cx| {
            while let Ok(ev) = rx.recv().await {
                let mut should_quit = false;
                let res = this.update(cx, |this, cx| match ev {
                    UpdateProgress::Downloading { downloaded, total } => {
                        this.update_state = UpdateState::Downloading {
                            info: info.clone(),
                            downloaded,
                            total,
                        };
                        cx.notify();
                    }
                    UpdateProgress::Installing => {
                        this.update_state = UpdateState::Installing(info.clone());
                        cx.notify();
                    }
                    UpdateProgress::Done => {
                        should_quit = true;
                        cx.quit();
                    }
                    UpdateProgress::Failed(msg) => {
                        this.update_state = UpdateState::Error(msg.clone());
                        this.toast(ToastKind::Error, "Update failed", Some(msg), cx);
                        cx.notify();
                    }
                });
                if res.is_err() || should_quit {
                    break;
                }
            }
        })
        .detach();
    }

    fn refresh_theme(&mut self, window: &Window, cx: &mut Context<Self>) {
        let t = ThemePalette::for_mode(self.prefs.theme, window.appearance());
        self.theme = t;
        self.home_view.update(cx, |v, cx| v.sync_theme(t, cx));
        self.terminal_dock.update(cx, |v, cx| {
            v.theme = t;
            cx.notify();
        });
        self.modal_state.sync_theme(t, cx);
        self.sidebar.sync_theme(t, cx);
        for tab in &self.tabs {
            if let Some(h) = &tab.health {
                h.update(cx, |v, cx| v.sync_theme(t, cx));
            }
            if let Some(r) = &tab.resources {
                r.update(cx, |v, cx| v.sync_theme(t, cx));
            }
            if let Some(l) = &tab.list {
                l.update(cx, |v, cx| v.sync_theme(t, cx));
            }
            if let Some(d) = &tab.detail {
                d.update(cx, |v, cx| v.sync_theme(t, cx));
            }
        }
        cx.notify();
    }

    fn toast(&mut self, kind: ToastKind, title: impl Into<String>, message: Option<String>, cx: &mut Context<Self>) {
        let id = uuid::Uuid::new_v4().to_string();
        let id_rm = id.clone();
        self.toasts.push(Toast {
            id,
            kind,
            title: title.into(),
            message,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(3500)).await;
            let _ = this.update(cx, |this, cx| {
                this.toasts.retain(|t| t.id != id_rm);
                cx.notify();
            });
        })
        .detach();
    }

    fn record_window_bounds(&mut self, window: &Window) {
        if let Some(state) = capture_window_bounds(window) {
            if self.prefs.window_state != Some(state) {
                self.prefs.window_state = Some(state);
                self.prefs.save();
            }
        }
    }

    fn open_contexts(&mut self, contexts: Vec<String>, cx: &mut Context<Self>) {
        if contexts.is_empty() {
            return;
        }
        let saved_ns = contexts
            .first()
            .and_then(|c| self.prefs.context_namespaces.get(c))
            .cloned()
            .unwrap_or_default();
        self.active_contexts = contexts.clone();
        self.prefs.last_contexts = contexts;
        self.prefs.save();
        self.route = Route::Explorer;
        self.tabs.clear();
        self.active_tab_idx = 0;

        let initial_path = self.prefs.initial_view.path().to_string();
        if let Some(content) = self.content_for_path(&initial_path) {
            self.open_in_new_tab(content, saved_ns, true, cx);
        }
        self.load_metadata_for_active_contexts(cx);
        cx.notify();
    }

    fn load_metadata_for_active_contexts(&mut self, cx: &mut Context<Self>) {
        let pool_ns = self.pool.clone();
        let ctxs_ns = self.active_contexts.clone();
        let (ns_tx, ns_rx) = async_channel::bounded(1);
        runtime::spawn(async move {
            let nss = fetch_namespaces(&pool_ns, &ctxs_ns).await;
            let _ = ns_tx.send(nss).await;
        });
        cx.spawn(async move |this, cx| {
            if let Ok(nss) = ns_rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    this.available_namespaces = nss.clone();
                    for tab in &this.tabs {
                        if let Some(h) = &tab.health {
                            h.update(cx, |v, cx| v.set_available_namespaces(nss.clone(), cx));
                        }
                        if let Some(r) = &tab.resources {
                            r.update(cx, |v, cx| v.set_available_namespaces(nss.clone(), cx));
                        }
                        if let Some(l) = &tab.list {
                            l.update(cx, |v, cx| v.set_available_namespaces(nss.clone(), cx));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();

        let pool_crd = self.pool.clone();
        let ctxs_crd = self.active_contexts.clone();
        let (crd_tx, crd_rx) = async_channel::bounded(1);
        runtime::spawn(async move {
            let crds = fetch_crds(&pool_crd, &ctxs_crd).await;
            let _ = crd_tx.send(crds).await;
        });
        cx.spawn(async move |this, cx| {
            if let Ok(crds) = crd_rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    this.crds = crds;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn content_for_path(&self, path: &str) -> Option<TabContent> {
        if path == "health" {
            Some(TabContent::Health)
        } else if path == "resources" {
            Some(TabContent::ResourcesOverview)
        } else {
            find_spec_by_path(path, &self.crds).map(|spec| TabContent::List { spec })
        }
    }

    fn instantiate_view_into_tab(
        &self,
        tab: &mut OpenTab,
        content: &TabContent,
        cx: &mut Context<Self>,
    ) {
        tab.health = None;
        tab.resources = None;
        tab.list = None;
        tab.detail = None;
        tab.compare = None;

        let pool = self.pool.clone();
        let ctxs = self.active_contexts.clone();
        let nss = tab.namespaces.clone();
        let avail = self.available_namespaces.clone();
        let theme = self.theme;

        match content {
            TabContent::Health => {
                tab.health = Some(cx.new(|cx| HealthView::new(pool, ctxs, nss, avail, theme, cx)));
            }
            TabContent::ResourcesOverview => {
                let metrics_iv = self.prefs.metrics_refresh_interval;
                tab.resources = Some(cx.new(|cx| {
                    ResourcesOverviewView::new(pool, ctxs, nss, avail, metrics_iv, theme, cx)
                }));
            }
            TabContent::List { spec } => {
                let sp = spec.clone();
                let saved_widths = self
                    .prefs
                    .column_widths
                    .get(&sp.path)
                    .cloned()
                    .unwrap_or_default();
                let saved_hidden = self
                    .prefs
                    .hidden_columns
                    .get(&sp.path)
                    .cloned()
                    .unwrap_or_default();
                let saved_sort = self.prefs.table_sorts.get(&sp.path).copied();
                let metrics_iv = self.prefs.metrics_refresh_interval;
                tab.list = Some(cx.new(|cx| {
                    ResourceListView::new(
                        sp,
                        pool,
                        ctxs,
                        nss,
                        avail,
                        saved_widths,
                        saved_hidden,
                        saved_sort,
                        metrics_iv,
                        theme,
                        cx,
                    )
                }));
            }
            TabContent::Detail { context, namespace, name, spec, initial_subtab } => {
                let (c, ns, nm, sp, st) = (context.clone(), namespace.clone(), name.clone(), spec.clone(), *initial_subtab);
                let log_prefs = self.prefs.log_viewer.clone();
                let labels_collapsed = self
                    .prefs
                    .detail_labels_collapsed
                    .get(&sp.kind)
                    .copied()
                    .unwrap_or(false);
                let metrics_iv = self.prefs.metrics_refresh_interval;
                tab.detail = Some(cx.new(|cx| {
                    ResourceDetailView::new(
                        pool,
                        c,
                        ns,
                        nm,
                        sp,
                        st,
                        &log_prefs,
                        labels_collapsed,
                        metrics_iv,
                        theme,
                        cx,
                    )
                }));
            }
            TabContent::Compare { left, right } => {
                let (l, r) = (left.clone(), right.clone());
                let cmp_prefs = self.prefs.compare;
                tab.compare = Some(cx.new(|cx| CompareView::new(pool, l, r, cmp_prefs, cx)));
            }
        }
    }

    fn navigate_current_tab(&mut self, content: TabContent, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            self.open_in_new_tab(content, Vec::new(), true, cx);
            return;
        }
        let idx = self.active_tab_idx;
        let namespaces = self.tabs[idx].namespaces.clone();
        let mut new_tab = OpenTab {
            history: self.tabs[idx].history[..=self.tabs[idx].history_idx].to_vec(),
            history_idx: self.tabs[idx].history_idx,
            namespaces,
            health: None,
            resources: None,
            list: None,
            detail: None,
            compare: None,
        };
        if new_tab.history[new_tab.history_idx].path() != content.path() {
            new_tab.history.push(content.clone());
            new_tab.history_idx = new_tab.history.len() - 1;
        } else {
            new_tab.history[new_tab.history_idx] = content.clone();
        }
        self.instantiate_view_into_tab(&mut new_tab, &content, cx);
        self.tabs[idx] = new_tab;
        cx.notify();
    }

    fn open_in_new_tab(
        &mut self,
        content: TabContent,
        namespaces: Vec<String>,
        switch_to: bool,
        cx: &mut Context<Self>,
    ) {
        let mut tab = OpenTab {
            history: vec![content.clone()],
            history_idx: 0,
            namespaces,
            health: None,
            resources: None,
            list: None,
            detail: None,
            compare: None,
        };
        self.instantiate_view_into_tab(&mut tab, &content, cx);
        self.tabs.push(tab);
        if switch_to {
            self.active_tab_idx = self.tabs.len() - 1;
        }
        cx.notify();
    }

    fn duplicate_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(cur) = self.tabs.get(self.active_tab_idx) {
            let content = cur.current_content().clone();
            let nss = cur.namespaces.clone();
            self.open_in_new_tab(content, nss, true, cx);
        }
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        let idx = self.active_tab_idx;
        if let Some(tab) = self.tabs.get(idx) {
            if tab.history_idx == 0 {
                return;
            }
            let next_hi = tab.history_idx - 1;
            let content = tab.history[next_hi].clone();
            let history = tab.history.clone();
            let namespaces = tab.namespaces.clone();
            let mut updated = OpenTab {
                history,
                history_idx: next_hi,
                namespaces,
                health: None,
                resources: None,
                list: None,
                detail: None,
                compare: None,
            };
            self.instantiate_view_into_tab(&mut updated, &content, cx);
            self.tabs[idx] = updated;
            cx.notify();
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        let idx = self.active_tab_idx;
        if let Some(tab) = self.tabs.get(idx) {
            if tab.history_idx + 1 >= tab.history.len() {
                return;
            }
            let next_hi = tab.history_idx + 1;
            let content = tab.history[next_hi].clone();
            let history = tab.history.clone();
            let namespaces = tab.namespaces.clone();
            let mut updated = OpenTab {
                history,
                history_idx: next_hi,
                namespaces,
                health: None,
                resources: None,
                list: None,
                detail: None,
                compare: None,
            };
            self.instantiate_view_into_tab(&mut updated, &content, cx);
            self.tabs[idx] = updated;
            cx.notify();
        }
    }

    fn set_active_tab_namespaces(&mut self, namespaces: Vec<String>, cx: &mut Context<Self>) {
        // Persist selected namespaces per active context (1:1 Aptakube `context.${ctx}.current-namespaces`)
        for c in &self.active_contexts {
            if namespaces.is_empty() {
                self.prefs.context_namespaces.remove(c);
            } else {
                self.prefs.context_namespaces.insert(c.clone(), namespaces.clone());
            }
        }
        self.prefs.save();

        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            tab.namespaces = namespaces.clone();
            let ctxs = self.active_contexts.clone();
            if let Some(h) = &tab.health {
                h.update(cx, |v, cx| v.update_scope(ctxs.clone(), namespaces.clone(), cx));
            }
            if let Some(r) = &tab.resources {
                r.update(cx, |v, cx| v.update_scope(ctxs.clone(), namespaces.clone(), cx));
            }
            if let Some(l) = &tab.list {
                l.update(cx, |v, cx| v.update_scope(ctxs, namespaces, cx));
            }
            cx.notify();
        }
    }

    fn sync_all_tabs_contexts(&mut self, cx: &mut Context<Self>) {
        let ctxs = self.active_contexts.clone();
        for tab in &self.tabs {
            let nss = tab.namespaces.clone();
            if let Some(h) = &tab.health {
                h.update(cx, |v, cx| v.update_scope(ctxs.clone(), nss.clone(), cx));
            }
            if let Some(r) = &tab.resources {
                r.update(cx, |v, cx| v.update_scope(ctxs.clone(), nss.clone(), cx));
            }
            if let Some(l) = &tab.list {
                l.update(cx, |v, cx| v.update_scope(ctxs.clone(), nss.clone(), cx));
            }
        }
    }

    fn open_nav_path(&mut self, path: &str, new_tab: bool, cx: &mut Context<Self>) {
        let Some(content) = self.content_for_path(path) else {
            return;
        };
        if new_tab {
            let nss = self.tabs.get(self.active_tab_idx).map(|t| t.namespaces.clone()).unwrap_or_default();
            self.open_in_new_tab(content, nss, true, cx);
        } else {
            self.navigate_current_tab(content, cx);
        }
    }

    fn open_detail(
        &mut self,
        context: String,
        namespace: Option<String>,
        name: String,
        spec: ResourceSpec,
        subtab: DetailSubTab,
        new_tab: bool,
        cx: &mut Context<Self>,
    ) {
        let content = TabContent::Detail {
            context,
            namespace,
            name,
            spec,
            initial_subtab: subtab,
        };
        if new_tab {
            let nss = self.tabs.get(self.active_tab_idx).map(|t| t.namespaces.clone()).unwrap_or_default();
            self.open_in_new_tab(content, nss, true, cx);
        } else {
            self.navigate_current_tab(content, cx);
        }
    }

    fn close_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.tabs.len() <= 1 {
            return;
        }
        if idx < self.tabs.len() {
            self.tabs.remove(idx);
            if self.active_tab_idx >= self.tabs.len() {
                self.active_tab_idx = self.tabs.len() - 1;
            }
            cx.notify();
        }
    }

    fn switch_to_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.tabs.len() {
            self.active_tab_idx = idx;
            cx.notify();
        }
    }

    fn load_editing_context(&mut self, ctx_name: &str, cx: &mut Context<Self>) {
        self.modal_state.editing_context = Some(ctx_name.to_string());
        let alias = self
            .prefs
            .contexts
            .get(ctx_name)
            .and_then(|p| p.alias.clone())
            .unwrap_or_default();
        let tags = self
            .prefs
            .contexts
            .get(ctx_name)
            .map(|p| p.tags.join(", "))
            .unwrap_or_default();
        self.modal_state.ctx_alias_input.update(cx, |i, cx| i.set_value(alias, cx));
        self.modal_state.ctx_tags_input.update(cx, |i, cx| i.set_value(tags, cx));
    }

    fn execute_selected_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.active_modal, Some(ActiveModal::CommandPalette)) {
            return;
        }
        let q = self.modal_state.cmd_input.read(cx).value().to_string();
        if let Some(scope) = self.modal_state.cmd_scope.clone() {
            let items = filtered_scoped_items(&self.modal_state, &q);
            if items.is_empty() {
                return;
            }
            let idx = self.modal_state.cmd_selected_idx.min(items.len() - 1);
            let item = items[idx];
            let act = ModalAction::OpenScopedInstance {
                context: item.context.clone(),
                namespace: item.namespace.clone(),
                name: item.name.clone(),
                spec: scope,
            };
            self.handle_modal_action(act, window, cx);
            return;
        }
        let entries = command_palette_entries(&q, &self.crds);
        if entries.is_empty() {
            return;
        }
        let idx = self.modal_state.cmd_selected_idx.min(entries.len() - 1);
        let action = entries.into_iter().nth(idx).map(|e| e.action);
        if let Some(act) = action {
            self.handle_modal_action(act, window, cx);
        }
    }

    fn is_text_input_focused(&self, window: &Window, cx: &App) -> bool {
        if self.terminal_dock.read(cx).focus_handle(cx).is_focused(window) {
            return true;
        }
        if self.sidebar.crd_filter_input.read(cx).focus_handle(cx).is_focused(window) {
            return true;
        }
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            if let Some(l) = &tab.list {
                if l.read(cx).is_input_focused(window, cx) {
                    return true;
                }
            }
            if let Some(h) = &tab.health {
                if h.read(cx).is_input_focused(window, cx) {
                    return true;
                }
            }
            if let Some(r) = &tab.resources {
                if r.read(cx).is_input_focused(window, cx) {
                    return true;
                }
            }
            if let Some(d) = &tab.detail {
                if d.read(cx).is_input_focused(window, cx) {
                    return true;
                }
            }
        }
        false
    }

    fn handle_global_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = event.keystroke.key.as_str();
        if let Some(ref modal) = self.active_modal {
            if k == "escape" {
                self.active_modal = None;
                cx.notify();
                return;
            }
            if matches!(modal, ActiveModal::CommandPalette) {
                let q = self.modal_state.cmd_input.read(cx).value().to_string();
                if k == "tab" && self.modal_state.cmd_scope.is_none() {
                    let entries = command_palette_entries(&q, &self.crds);
                    if !entries.is_empty() {
                        let idx = self.modal_state.cmd_selected_idx.min(entries.len() - 1);
                        if let Some(spec) = entries[idx].tab_spec.clone() {
                            self.handle_modal_action(ModalAction::EnterPaletteScope(spec), window, cx);
                        }
                    }
                    return;
                }
                if k == "backspace" && q.is_empty() && self.modal_state.cmd_scope.is_some() {
                    self.handle_modal_action(ModalAction::ExitPaletteScope, window, cx);
                    return;
                }
                let len = if self.modal_state.cmd_scope.is_some() {
                    filtered_scoped_items(&self.modal_state, &q).len()
                } else {
                    command_palette_entries(&q, &self.crds).len()
                };
                if len > 0 {
                    match k {
                        "down" => {
                            self.modal_state.cmd_selected_idx = (self.modal_state.cmd_selected_idx + 1) % len;
                            cx.notify();
                        }
                        "up" => {
                            self.modal_state.cmd_selected_idx = (self.modal_state.cmd_selected_idx + len - 1) % len;
                            cx.notify();
                        }
                        "enter" => {
                            self.execute_selected_command_palette(window, cx);
                        }
                        _ => {}
                    }
                }
            }
            return;
        }
        if self.route == Route::Home {
            let search_focused = self.home_view.read(cx).is_search_focused(window, cx);
            if k == "escape" {
                self.home_view.update(cx, |h, cx| h.clear_selection(cx));
                return;
            }
            if !search_focused && k == "enter" {
                let selected = self.home_view.update(cx, |h, cx| h.take_selected_contexts(cx));
                if !selected.is_empty() {
                    self.open_contexts(selected, cx);
                }
                return;
            }
            if !search_focused
                && crate::theme::is_primary_modifier(&event.keystroke.modifiers)
                && k == "a"
            {
                let names: Vec<String> = self.contexts.iter().map(|c| c.name.clone()).collect();
                self.home_view.update(cx, |h, cx| h.toggle_select_all(&names, cx));
                return;
            }
            return;
        }
        if self.route != Route::Explorer
            || event.keystroke.modifiers.platform
            || event.keystroke.modifiers.control
            || self.is_text_input_focused(window, cx)
        {
            return;
        }
        if let Some(t) = self.pending_g_chord {
            self.pending_g_chord = None;
            if t.elapsed() < Duration::from_secs(2) {
                let target = match k {
                    "o" => Some("health"),
                    "r" => Some("resources"),
                    "n" => Some("v1/Node"),
                    "d" => Some("apps/v1/Deployment"),
                    "p" => Some("v1/Pod"),
                    "s" => Some("v1/Service"),
                    "h" => Some("helm/v1/Release"),
                    "c" => Some("v1/ConfigMap"),
                    "t" => Some("v1/Secret"),
                    "v" => Some("v1/PersistentVolumeClaim"),
                    _ => None,
                };
                if let Some(path) = target {
                    self.open_nav_path(path, false, cx);
                }
                return;
            }
        }
        if k == "g" {
            self.pending_g_chord = Some(Instant::now());
        }
    }

    fn handle_home_action(&mut self, action: HomeAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            HomeAction::OpenContexts(ctxs) => self.open_contexts(ctxs, cx),
            HomeAction::OpenTerminal(ctxs) => {
                let ctx = ctxs.into_iter().next();
                if let Err(e) = self.terminal_dock.update(cx, |d, cx| d.open_target(TerminalTarget::LocalShell { context: ctx }, window, cx)) {
                    self.toast(ToastKind::Error, "Terminal failed", Some(format!("{e:#}")), cx);
                }
                cx.notify();
            }
            HomeAction::RefreshContexts => {
                let (ctxs, dups) = load_contexts_with_duplicates(self.prefs.kubeconfigs.as_deref());
                self.contexts = ctxs;
                self.duplicate_contexts = dups;
                self.pool.update_contexts(&self.contexts);
                self.toast(ToastKind::Info, format!("Loaded {} contexts", self.contexts.len()), None, cx);
            }
            HomeAction::SetViewMode(vm) => {
                self.prefs.view_mode = vm;
                self.prefs.save();
                cx.notify();
            }
            HomeAction::SetGridColumns(n) => {
                self.prefs.grid_columns = n.clamp(2, 4);
                self.prefs.save();
                cx.notify();
            }
            HomeAction::SetGroupsExpanded { workspaces, contexts } => {
                self.prefs.home_workspaces_expanded = workspaces;
                self.prefs.home_contexts_expanded = contexts;
                self.prefs.save();
            }
            HomeAction::CycleTheme => {
                self.prefs.theme = self.prefs.theme.cycle();
                self.prefs.save();
                self.refresh_theme(window, cx);
            }
            HomeAction::OpenSettings => {
                self.active_modal = Some(ActiveModal::Settings(SettingsTab::General));
                cx.notify();
            }
            HomeAction::OpenShortcuts => {
                self.active_modal = Some(ActiveModal::Shortcuts);
                cx.notify();
            }
            HomeAction::NewWorkspace(ctxs) => {
                self.modal_state.ws_name_input.update(cx, |i, cx| {
                    i.set_value("", cx);
                    i.focus(window, cx);
                });
                self.active_modal = Some(ActiveModal::WorkspaceEditor { existing: None, contexts: ctxs });
                cx.notify();
            }
            HomeAction::EditWorkspace(ws) => {
                self.modal_state.ws_name_input.update(cx, |i, cx| {
                    i.set_value(ws.name.clone(), cx);
                    i.focus(window, cx);
                });
                let ctxs = ws.contexts.clone();
                self.active_modal = Some(ActiveModal::WorkspaceEditor { existing: Some(ws), contexts: ctxs });
                cx.notify();
            }
            HomeAction::DuplicateWorkspace(ws) => {
                let dup = Workspace {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: format!("{} (copy)", ws.name),
                    contexts: ws.contexts,
                    namespaces: ws.namespaces,
                };
                self.prefs.workspaces.push(dup);
                self.prefs.save();
                self.toast(ToastKind::Success, "Workspace duplicated", None, cx);
            }
            HomeAction::DeleteWorkspace(id) => {
                self.prefs.workspaces.retain(|w| w.id != id);
                self.prefs.save();
                self.toast(ToastKind::Success, "Workspace deleted", None, cx);
            }
            HomeAction::EditContext(ctx) => {
                self.load_editing_context(&ctx, cx);
                self.active_modal = Some(ActiveModal::Settings(SettingsTab::Contexts));
                cx.notify();
            }
            HomeAction::ToggleLock(ctx) => {
                let locked = self.prefs.toggle_context_locked(&ctx);
                self.toast(
                    ToastKind::Info,
                    if locked { format!("Locked {ctx}") } else { format!("Unlocked {ctx}") },
                    None,
                    cx,
                );
            }
            HomeAction::RevealKubeconfig(path) => {
                #[cfg(target_os = "macos")]
                {
                    let _ = std::process::Command::new("open").arg("-R").arg(&path).spawn();
                }
                #[cfg(not(target_os = "macos"))]
                {
                    if let Some(parent) = path.parent() {
                        let _ = open::that(parent);
                    }
                }
            }
        }
    }

    fn handle_sidebar_action(&mut self, action: SidebarAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            SidebarAction::GoHome => {
                self.sidebar.context_dropdown_open = false;
                self.route = Route::Home;
                cx.notify();
            }
            SidebarAction::GoBack => self.go_back(cx),
            SidebarAction::GoForward => self.go_forward(cx),
            SidebarAction::NavigateNav(path) => {
                self.open_nav_path(&path, false, cx);
            }
            SidebarAction::OpenNavInNewTab(path) => {
                self.open_nav_path(&path, true, cx);
            }
            SidebarAction::ToggleFavorite(path) => {
                let was_fav = self.prefs.is_favorite(&path);
                self.prefs.toggle_favorite(&path);
                let label = path.split('/').last().unwrap_or(&path);
                self.toast(
                    ToastKind::Info,
                    if was_fav {
                        format!("Removed {label} from Favorites")
                    } else {
                        format!("Pinned {label} to Favorites")
                    },
                    None,
                    cx,
                );
            }
            SidebarAction::ToggleGroup(grp) => {
                if !self.sidebar.expanded_groups.remove(&grp) {
                    self.sidebar.expanded_groups.insert(grp);
                }
                let mut groups: Vec<String> = self.sidebar.expanded_groups.iter().cloned().collect();
                groups.sort();
                self.prefs.sidebar_expanded_groups = Some(groups);
                self.prefs.save();
                cx.notify();
            }
            SidebarAction::RefreshCrds => {
                self.load_metadata_for_active_contexts(cx);
                self.toast(ToastKind::Info, "Refreshing CRDs…", None, cx);
            }
            SidebarAction::OpenCommandPalette => {
                self.modal_state.cmd_selected_idx = 0;
                self.modal_state.cmd_scope = None;
                self.modal_state.cmd_scope_items.clear();
                self.modal_state.cmd_scope_loading = false;
                self.modal_state.cmd_input.update(cx, |i, cx| {
                    i.clear(cx);
                    i.focus(window, cx);
                });
                self.active_modal = Some(ActiveModal::CommandPalette);
                cx.notify();
            }
            SidebarAction::OpenCreateResource => {
                let target = self.active_contexts.first().cloned().unwrap_or_default();
                self.modal_state.create_editor.update(cx, |ed, cx| ed.set_value(YAML_TEMPLATES[0].1, cx));
                self.active_modal = Some(ActiveModal::CreateResource {
                    target_context: target,
                    selected_template: YAML_TEMPLATES[0].0,
                });
                cx.notify();
            }
            SidebarAction::ToggleContextDropdown => {
                self.sidebar.context_dropdown_open = !self.sidebar.context_dropdown_open;
                cx.notify();
            }
            SidebarAction::ToggleContext(cn) => {
                if let Some(pos) = self.active_contexts.iter().position(|c| c == &cn) {
                    if self.active_contexts.len() > 1 {
                        self.active_contexts.remove(pos);
                    }
                } else {
                    self.active_contexts.push(cn);
                }
                self.prefs.last_contexts = self.active_contexts.clone();
                self.prefs.save();
                self.sync_all_tabs_contexts(cx);
                self.load_metadata_for_active_contexts(cx);
                cx.notify();
            }
            SidebarAction::OnlyContext(cn) => {
                self.sidebar.context_dropdown_open = false;
                self.active_contexts = vec![cn];
                self.prefs.last_contexts = self.active_contexts.clone();
                self.prefs.save();
                self.sync_all_tabs_contexts(cx);
                self.load_metadata_for_active_contexts(cx);
                cx.notify();
            }
            SidebarAction::SaveAsWorkspace => {
                self.sidebar.context_dropdown_open = false;
                self.modal_state.ws_name_input.update(cx, |i, cx| {
                    i.set_value("", cx);
                    i.focus(window, cx);
                });
                self.active_modal = Some(ActiveModal::WorkspaceEditor {
                    existing: None,
                    contexts: self.active_contexts.clone(),
                });
                cx.notify();
            }
            SidebarAction::SelectTab(i) => self.switch_to_tab(i, cx),
            SidebarAction::CloseTab(i) => self.close_tab(i, cx),
            SidebarAction::DuplicateTab => self.duplicate_active_tab(cx),
            SidebarAction::OpenPortForwards => {
                self.active_modal = Some(ActiveModal::PortForwards {
                    prefill_ctx: String::new(),
                    prefill_ns: String::new(),
                    prefill_kind: String::new(),
                    prefill_name: String::new(),
                    prefill_port: String::new(),
                });
                cx.notify();
            }
            SidebarAction::OpenPortForwardUrl(port) => {
                let _ = open::that(format!("http://localhost:{port}"));
            }
            SidebarAction::StopPortForward(id) => {
                self.port_forwards.stop(&id);
                self.toast(ToastKind::Info, "Port forward stopped", None, cx);
            }
            SidebarAction::StartSavedPortForward(spf) => {
                self.handle_modal_action(
                    ModalAction::StartPortForward {
                        context: spf.context,
                        namespace: spf.namespace,
                        kind: spf.kind,
                        name: spf.name,
                        local_port: spf.local_port,
                        target_port: spf.target_port,
                    },
                    window,
                    cx,
                );
            }
        }
    }

    fn handle_modal_action(&mut self, action: ModalAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            ModalAction::Close => {
                self.active_modal = None;
                cx.notify();
            }
            ModalAction::NavigatePath(p) => {
                self.active_modal = None;
                self.open_nav_path(&p, false, cx);
            }
            ModalAction::EnterPaletteScope(spec) => {
                self.modal_state.cmd_scope = Some(spec.clone());
                self.modal_state.cmd_scope_items.clear();
                self.modal_state.cmd_scope_loading = true;
                self.modal_state.cmd_selected_idx = 0;
                self.modal_state.cmd_input.update(cx, |i, cx| {
                    i.clear(cx);
                    i.focus(window, cx);
                });
                let pool = self.pool.clone();
                let ctxs = self.active_contexts.clone();
                let target_path = spec.path.clone();

                // 0ms Instant Hydration from shared ResourceStore if already cached
                let mut cached_all = Vec::new();
                let mut missing_ctxs = Vec::new();
                for c in &ctxs {
                    if let Some(items) = pool.store().query(c, &[], &spec) {
                        cached_all.extend(items);
                    } else {
                        missing_ctxs.push(c.clone());
                    }
                }
                if missing_ctxs.is_empty() {
                    cached_all.sort_by(|a, b| a.name.cmp(&b.name));
                    self.modal_state.cmd_scope_items = cached_all;
                    self.modal_state.cmd_scope_loading = false;
                    cx.notify();
                    return;
                }
                if !cached_all.is_empty() {
                    cached_all.sort_by(|a, b| a.name.cmp(&b.name));
                    self.modal_state.cmd_scope_items = cached_all.clone();
                }
                let (tx, rx) = async_channel::bounded(1);
                runtime::spawn(async move {
                    let mut all = cached_all;
                    for c in &missing_ctxs {
                        if let Ok(items) = fetch_resource_list(&pool, c, &[], &spec).await {
                            pool.store().put_snapshot(c, &[], &spec, items.clone());
                            all.extend(items);
                        }
                    }
                    all.sort_by(|a, b| a.name.cmp(&b.name));
                    let _ = tx.send(all).await;
                });
                cx.spawn(async move |this, cx| {
                    if let Ok(items) = rx.recv().await {
                        let _ = this.update(cx, |this, cx| {
                            if this.modal_state.cmd_scope.as_ref().map(|s| s.path.as_str()) == Some(target_path.as_str()) {
                                this.modal_state.cmd_scope_items = items;
                                this.modal_state.cmd_scope_loading = false;
                                this.modal_state.cmd_selected_idx = 0;
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();
                cx.notify();
            }
            ModalAction::ExitPaletteScope => {
                self.modal_state.cmd_scope = None;
                self.modal_state.cmd_scope_items.clear();
                self.modal_state.cmd_scope_loading = false;
                self.modal_state.cmd_selected_idx = 0;
                self.modal_state.cmd_input.update(cx, |i, cx| i.focus(window, cx));
                cx.notify();
            }
            ModalAction::OpenScopedInstance { context, namespace, name, spec } => {
                self.active_modal = None;
                self.modal_state.cmd_scope = None;
                self.open_detail(context, namespace, name, spec, DetailSubTab::Overview, false, cx);
            }
            ModalAction::OpenShortcuts => {
                self.active_modal = Some(ActiveModal::Shortcuts);
                cx.notify();
            }
            ModalAction::GoHome => {
                self.active_modal = None;
                self.route = Route::Home;
                cx.notify();
            }
            ModalAction::OpenTerminal => {
                self.active_modal = None;
                let ctx = self.active_contexts.first().cloned();
                if let Err(e) = self.terminal_dock.update(cx, |d, cx| d.toggle(ctx, window, cx)) {
                    self.toast(ToastKind::Error, "Terminal failed", Some(format!("{e:#}")), cx);
                }
                cx.notify();
            }
            ModalAction::OpenCreateResource => {
                let target = self.active_contexts.first().cloned().unwrap_or_default();
                self.modal_state.create_editor.update(cx, |ed, cx| ed.set_value(YAML_TEMPLATES[0].1, cx));
                self.active_modal = Some(ActiveModal::CreateResource {
                    target_context: target,
                    selected_template: YAML_TEMPLATES[0].0,
                });
                cx.notify();
            }
            ModalAction::OpenPortForwards => {
                self.active_modal = Some(ActiveModal::PortForwards {
                    prefill_ctx: String::new(),
                    prefill_ns: String::new(),
                    prefill_kind: String::new(),
                    prefill_name: String::new(),
                    prefill_port: String::new(),
                });
                cx.notify();
            }
            ModalAction::OpenSettings => {
                self.active_modal = Some(ActiveModal::Settings(SettingsTab::General));
                cx.notify();
            }
            ModalAction::ApplyCreateYaml { context, yaml } => {
                let pool = self.pool.clone();
                let (tx, rx) = async_channel::bounded(1);
                runtime::spawn(async move {
                    let _ = tx.send(apply_yaml(&pool, &context, &yaml).await).await;
                });
                self.active_modal = None;
                cx.spawn(async move |this, cx| {
                    if let Ok(res) = rx.recv().await {
                        let _ = this.update(cx, |this, cx| match res {
                            Ok(applied) => this.toast(ToastKind::Success, "Applied YAML", Some(applied.join(", ")), cx),
                            Err(e) => this.toast(ToastKind::Error, "Apply failed", Some(e.to_string()), cx),
                        });
                    }
                })
                .detach();
            }
            ModalAction::StartPortForward { context, namespace, kind, name, local_port, target_port } => {
                let mgr = self.port_forwards.clone();
                let pool = self.pool.clone();
                let (tx, rx) = async_channel::bounded(1);
                runtime::spawn(async move {
                    let _ = tx.send(mgr.start(&pool, context, namespace, kind, name, local_port, target_port).await).await;
                });
                cx.spawn(async move |this, cx| {
                    if let Ok(res) = rx.recv().await {
                        let _ = this.update(cx, |this, cx| match res {
                            Ok(entry) => {
                                this.toast(ToastKind::Success, format!("Forwarding localhost:{} → :{}", entry.local_port, entry.target_port), None, cx);
                                cx.notify();
                            }
                            Err(e) => this.toast(ToastKind::Error, "Port forward failed", Some(e.to_string()), cx),
                        });
                    }
                })
                .detach();
            }
            ModalAction::StopPortForward(id) => {
                self.port_forwards.stop(&id);
                self.toast(ToastKind::Info, "Port forward stopped", None, cx);
                cx.notify();
            }
            ModalAction::ConfirmScale { context, namespace, spec, name, replicas } => {
                let pool = self.pool.clone();
                let (tx, rx) = async_channel::bounded(1);
                let nm = name.clone();
                runtime::spawn(async move {
                    let _ = tx.send(scale_resource(&pool, &context, &spec, &namespace, &name, replicas).await).await;
                });
                self.active_modal = None;
                cx.spawn(async move |this, cx| {
                    if let Ok(res) = rx.recv().await {
                        let _ = this.update(cx, |this, cx| match res {
                            Ok(_) => this.toast(ToastKind::Success, format!("Scaled {nm} to {replicas}"), None, cx),
                            Err(e) => this.toast(ToastKind::Error, "Scale failed", Some(e.to_string()), cx),
                        });
                    }
                })
                .detach();
            }
            ModalAction::ConfirmAction(pending) => {
                self.active_modal = None;
                let pool = self.pool.clone();
                match pending {
                    PendingConfirmAction::Restart { context, namespace, spec, name } => {
                        let nm = name.clone();
                        let (tx, rx) = async_channel::bounded(1);
                        runtime::spawn(async move {
                            let _ = tx.send(restart_rollout(&pool, &context, &spec, &namespace, &name).await).await;
                        });
                        cx.spawn(async move |this, cx| {
                            if let Ok(res) = rx.recv().await {
                                let _ = this.update(cx, |this, cx| match res {
                                    Ok(_) => this.toast(ToastKind::Success, format!("Restarted {nm}"), Some("Pods will be recreated shortly.".into()), cx),
                                    Err(e) => this.toast(ToastKind::Error, "Restart failed", Some(e.to_string()), cx),
                                });
                            }
                        })
                        .detach();
                    }
                    PendingConfirmAction::ToggleCordon { context, name, unschedulable } => {
                        let nm = name.clone();
                        let (tx, rx) = async_channel::bounded(1);
                        runtime::spawn(async move {
                            let _ = tx.send(set_node_unschedulable(&pool, &context, &name, unschedulable).await).await;
                        });
                        cx.spawn(async move |this, cx| {
                            if let Ok(res) = rx.recv().await {
                                let _ = this.update(cx, |this, cx| match res {
                                    Ok(_) => this.toast(
                                        ToastKind::Success,
                                        if unschedulable { format!("Cordoned {nm}") } else { format!("Uncordoned {nm}") },
                                        None,
                                        cx,
                                    ),
                                    Err(e) => this.toast(ToastKind::Error, "Cordon failed", Some(e.to_string()), cx),
                                });
                            }
                        })
                        .detach();
                    }
                    PendingConfirmAction::TriggerCronJob { context, namespace, name } => {
                        let (tx, rx) = async_channel::bounded(1);
                        runtime::spawn(async move {
                            let _ = tx.send(trigger_cronjob(&pool, &context, &namespace, &name).await).await;
                        });
                        cx.spawn(async move |this, cx| {
                            if let Ok(res) = rx.recv().await {
                                let _ = this.update(cx, |this, cx| match res {
                                    Ok(job) => this.toast(ToastKind::Success, format!("Created Job {job}"), None, cx),
                                    Err(e) => this.toast(ToastKind::Error, "Trigger failed", Some(e.to_string()), cx),
                                });
                            }
                        })
                        .detach();
                    }
                    PendingConfirmAction::ToggleCronJobSuspend { context, namespace, name, suspend } => {
                        let nm = name.clone();
                        let (tx, rx) = async_channel::bounded(1);
                        runtime::spawn(async move {
                            let _ = tx.send(set_cronjob_suspend(&pool, &context, &namespace, &name, suspend).await).await;
                        });
                        cx.spawn(async move |this, cx| {
                            if let Ok(res) = rx.recv().await {
                                let _ = this.update(cx, |this, cx| match res {
                                    Ok(_) => this.toast(
                                        ToastKind::Success,
                                        if suspend { format!("Suspended {nm}") } else { format!("Resumed {nm}") },
                                        None,
                                        cx,
                                    ),
                                    Err(e) => this.toast(ToastKind::Error, "CronJob update failed", Some(e.to_string()), cx),
                                });
                            }
                        })
                        .detach();
                    }
                    PendingConfirmAction::DrainNode { context, name } => {
                        let nm = name.clone();
                        let (tx, rx) = async_channel::bounded(1);
                        runtime::spawn(async move {
                            let _ = tx.send(drain_node(&pool, &context, &name).await).await;
                        });
                        cx.spawn(async move |this, cx| {
                            if let Ok(res) = rx.recv().await {
                                let _ = this.update(cx, |this, cx| match res {
                                    Ok(n) => this.toast(ToastKind::Success, format!("Drained {nm}"), Some(format!("Evicted {n} pods")), cx),
                                    Err(e) => this.toast(ToastKind::Error, "Drain failed", Some(e.to_string()), cx),
                                });
                            }
                        })
                        .detach();
                    }
                    PendingConfirmAction::HelmRollback { context, namespace, name, revision } => {
                        let nm = name.clone();
                        let (tx, rx) = async_channel::bounded(1);
                        runtime::spawn(async move {
                            let _ = tx.send(helm_rollback(&context, &namespace, &name, revision).await).await;
                        });
                        cx.spawn(async move |this, cx| {
                            if let Ok(res) = rx.recv().await {
                                let _ = this.update(cx, |this, cx| match res {
                                    Ok(msg) => this.toast(ToastKind::Success, format!("Rolled back {nm}"), (!msg.is_empty()).then_some(msg), cx),
                                    Err(e) => this.toast(ToastKind::Error, "Helm rollback failed", Some(e.to_string()), cx),
                                });
                            }
                        })
                        .detach();
                    }
                    PendingConfirmAction::HelmUninstall { context, namespace, name } => {
                        let nm = name.clone();
                        let (tx, rx) = async_channel::bounded(1);
                        runtime::spawn(async move {
                            let _ = tx.send(helm_uninstall(&context, &namespace, &name).await).await;
                        });
                        cx.spawn(async move |this, cx| {
                            if let Ok(res) = rx.recv().await {
                                let _ = this.update(cx, |this, cx| match res {
                                    Ok(msg) => this.toast(ToastKind::Success, format!("Uninstalled {nm}"), (!msg.is_empty()).then_some(msg), cx),
                                    Err(e) => this.toast(ToastKind::Error, "Helm uninstall failed", Some(e.to_string()), cx),
                                });
                            }
                        })
                        .detach();
                    }
                    PendingConfirmAction::Reconcile { context, namespace, spec, name } => {
                        let nm = name.clone();
                        let (tx, rx) = async_channel::bounded(1);
                        runtime::spawn(async move {
                            let _ = tx.send(trigger_reconcile(&pool, &context, &spec, namespace.as_deref(), &name).await).await;
                        });
                        cx.spawn(async move |this, cx| {
                            if let Ok(res) = rx.recv().await {
                                let _ = this.update(cx, |this, cx| match res {
                                    Ok(_) => this.toast(ToastKind::Success, format!("Triggered sync for {nm}"), None, cx),
                                    Err(e) => this.toast(ToastKind::Error, "Sync failed", Some(e.to_string()), cx),
                                });
                            }
                        })
                        .detach();
                    }
                }
                cx.notify();
            }
            ModalAction::ConfirmDelete(targets) => {
                let pool = self.pool.clone();
                let (tx, rx) = async_channel::bounded(1);
                let deleted_targets = targets.clone();
                runtime::spawn(async move {
                    let mut ok_names = Vec::new();
                    let mut errs = Vec::new();
                    for t in targets {
                        match delete_resource(&pool, &t.context, &t.spec, t.namespace.as_deref(), &t.name).await {
                            Ok(_) => ok_names.push(t.name),
                            Err(e) => errs.push(format!("{}: {e}", t.name)),
                        }
                    }
                    let _ = tx.send((ok_names, errs)).await;
                });
                self.active_modal = None;
                cx.spawn(async move |this, cx| {
                    if let Ok((ok_names, errs)) = rx.recv().await {
                        let _ = this.update(cx, |this, cx| {
                            if !ok_names.is_empty() {
                                let title = if ok_names.len() == 1 {
                                    format!("Deleted {}", ok_names[0])
                                } else {
                                    format!("Deleted {} resources", ok_names.len())
                                };
                                this.toast(ToastKind::Success, title, None, cx);
                                // Navigate back if the active tab is showing one of the deleted resources
                                let should_go_back = this
                                    .tabs
                                    .get(this.active_tab_idx)
                                    .map(|tab| match tab.current_content() {
                                        TabContent::Detail { context, namespace, name, spec, .. } => {
                                            deleted_targets.iter().any(|t| {
                                                &t.context == context
                                                    && &t.namespace == namespace
                                                    && &t.name == name
                                                    && t.spec.kind == spec.kind
                                            })
                                        }
                                        _ => false,
                                    })
                                    .unwrap_or(false);
                                if should_go_back {
                                    this.go_back(cx);
                                }
                            }
                            if !errs.is_empty() {
                                this.toast(ToastKind::Error, "Delete failed", Some(errs.join("; ")), cx);
                            }
                        });
                    }
                })
                .detach();
            }
            ModalAction::UnlockContexts(ctxs) => {
                for ctx in &ctxs {
                    if self.prefs.is_context_locked(ctx) {
                        self.prefs.toggle_context_locked(ctx);
                    }
                }
                self.toast(ToastKind::Info, format!("Unlocked {}", ctxs.join(", ")), None, cx);
                cx.notify();
            }
            ModalAction::SaveWorkspace { id, name, contexts } => {
                if let Some(eid) = id {
                    if let Some(ws) = self.prefs.workspaces.iter_mut().find(|w| w.id == eid) {
                        ws.name = name;
                        ws.contexts = contexts;
                    }
                } else {
                    self.prefs.workspaces.push(Workspace {
                        id: uuid::Uuid::new_v4().to_string(),
                        name,
                        contexts,
                        namespaces: Vec::new(),
                    });
                }
                self.prefs.save();
                self.active_modal = None;
                self.toast(ToastKind::Success, "Workspace saved", None, cx);
            }
            ModalAction::SetTheme(mode) => {
                self.prefs.theme = mode;
                self.prefs.save();
                self.refresh_theme(window, cx);
            }
            ModalAction::SetInitialView(iv) => {
                self.prefs.initial_view = iv;
                self.prefs.save();
                cx.notify();
            }
            ModalAction::SetStartupBehaviour(sb) => {
                self.prefs.startup_behaviour = sb;
                self.prefs.save();
                cx.notify();
            }
            ModalAction::SetMetricsRefreshInterval(iv) => {
                self.prefs.metrics_refresh_interval = iv;
                self.prefs.save();
                for tab in &self.tabs {
                    if let Some(r) = &tab.resources {
                        r.update(cx, |v, cx| v.set_metrics_interval(iv, cx));
                    }
                    if let Some(l) = &tab.list {
                        l.update(cx, |v, cx| v.set_metrics_interval(iv, cx));
                    }
                    if let Some(d) = &tab.detail {
                        d.update(cx, |v, cx| v.set_metrics_interval(iv, cx));
                    }
                }
                cx.notify();
            }
            ModalAction::SetLogFontSize(sz) => {
                self.prefs.log_viewer.font_size = sz;
                self.prefs.save();
                cx.notify();
            }
            ModalAction::SetLogFontFamily(fam) => {
                self.prefs.log_viewer.font_family = fam.clone();
                self.modal_state.log_font_family_input.update(cx, |i, cx| i.set_value(fam, cx));
                self.prefs.save();
                cx.notify();
            }
            ModalAction::SetTerminalFontSize(sz) => {
                self.prefs.terminal.font_size = sz;
                let ff = self.prefs.terminal.font_family.clone();
                self.terminal_dock.update(cx, |d, cx| d.update_font(sz, ff, window, cx));
                self.prefs.save();
                cx.notify();
            }
            ModalAction::SetTerminalFontFamily(fam) => {
                self.prefs.terminal.font_family = fam.clone();
                self.modal_state.term_font_family_input.update(cx, |i, cx| i.set_value(fam.clone(), cx));
                let sz = self.prefs.terminal.font_size;
                self.terminal_dock.update(cx, |d, cx| d.update_font(sz, fam, window, cx));
                self.prefs.save();
                cx.notify();
            }
            ModalAction::SelectSettingsTab(tab) => {
                if tab == SettingsTab::Contexts {
                    if let Some(first) = self
                        .modal_state
                        .editing_context
                        .clone()
                        .or_else(|| self.contexts.first().map(|c| c.name.clone()))
                    {
                        self.load_editing_context(&first, cx);
                    }
                }
                self.active_modal = Some(ActiveModal::Settings(tab));
                cx.notify();
            }
            ModalAction::SelectEditingContext(ctx) => {
                self.load_editing_context(&ctx, cx);
                cx.notify();
            }
            ModalAction::SaveContextMeta { context, alias, tags_csv } => {
                let entry = self.prefs.contexts.entry(context.clone()).or_default();
                entry.alias = if alias.trim().is_empty() { None } else { Some(alias.trim().to_string()) };
                entry.tags = tags_csv
                    .split(',')
                    .map(|s| s.trim().trim_start_matches('#').to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                self.prefs.save();
                self.toast(ToastKind::Success, format!("Saved settings for {context}"), None, cx);
            }
            ModalAction::SetContextColor { context, color } => {
                let entry = self.prefs.contexts.entry(context).or_default();
                entry.color = color;
                self.prefs.save();
                cx.notify();
            }
            ModalAction::ToggleContextLock(ctx) => {
                let locked = self.prefs.toggle_context_locked(&ctx);
                self.toast(
                    ToastKind::Info,
                    if locked { format!("Locked {ctx}") } else { format!("Unlocked {ctx}") },
                    None,
                    cx,
                );
            }
            ModalAction::AddKubeconfigPath(path_str) => {
                let mut paths = self.prefs.kubeconfigs.clone().unwrap_or_else(|| {
                    crate::k8s::contexts::discover_kubeconfig_paths(None)
                        .into_iter()
                        .map(|p| p.display().to_string())
                        .collect()
                });
                if !paths.contains(&path_str) {
                    paths.push(path_str);
                }
                self.prefs.kubeconfigs = Some(paths);
                self.prefs.save();
                self.modal_state.kubeconfig_path_input.update(cx, |i, cx| i.clear(cx));
                let (ctxs, dups) = load_contexts_with_duplicates(self.prefs.kubeconfigs.as_deref());
                self.contexts = ctxs;
                self.duplicate_contexts = dups;
                self.pool.update_contexts(&self.contexts);
                self.toast(ToastKind::Success, format!("Loaded {} contexts", self.contexts.len()), None, cx);
            }
            ModalAction::RemoveKubeconfigPath(path_str) => {
                if let Some(mut paths) = self.prefs.kubeconfigs.clone() {
                    paths.retain(|p| p != &path_str);
                    self.prefs.kubeconfigs = if paths.is_empty() { None } else { Some(paths) };
                    self.prefs.save();
                    let (ctxs, dups) = load_contexts_with_duplicates(self.prefs.kubeconfigs.as_deref());
                    self.contexts = ctxs;
                    self.duplicate_contexts = dups;
                    self.pool.update_contexts(&self.contexts);
                    cx.notify();
                }
            }
            ModalAction::ResetKubeconfigPaths => {
                self.prefs.kubeconfigs = None;
                self.prefs.save();
                let (ctxs, dups) = load_contexts_with_duplicates(None);
                self.contexts = ctxs;
                self.duplicate_contexts = dups;
                self.pool.update_contexts(&self.contexts);
                self.toast(ToastKind::Info, "Reset to default kubeconfig discovery", None, cx);
            }
            ModalAction::RevealPath(path) => {
                #[cfg(target_os = "macos")]
                {
                    let _ = std::process::Command::new("open").arg("-R").arg(&path).spawn();
                }
                #[cfg(not(target_os = "macos"))]
                {
                    if let Some(parent) = path.parent() {
                        let _ = open::that(parent);
                    }
                }
            }
            ModalAction::EditWorkspaceFromSettings(ws) => {
                self.modal_state.ws_name_input.update(cx, |i, cx| {
                    i.set_value(ws.name.clone(), cx);
                    i.focus(window, cx);
                });
                let ctxs = ws.contexts.clone();
                self.active_modal = Some(ActiveModal::WorkspaceEditor { existing: Some(ws), contexts: ctxs });
                cx.notify();
            }
            ModalAction::DeleteWorkspaceFromSettings(id) => {
                self.prefs.workspaces.retain(|w| w.id != id);
                self.prefs.save();
                self.toast(ToastKind::Success, "Workspace deleted", None, cx);
            }
            ModalAction::SetAutoCheckUpdates(enabled) => {
                self.prefs.auto_check_updates = enabled;
                self.prefs.save();
                cx.notify();
            }
            ModalAction::CheckForUpdates => {
                self.trigger_update_check(true, cx);
            }
            ModalAction::OpenUpdateModal => {
                self.active_modal = Some(ActiveModal::Update);
                cx.notify();
            }
            ModalAction::StartUpdateInstall => {
                self.start_update_install(cx);
            }
            ModalAction::SkipUpdateVersion(ver) => {
                self.prefs.skipped_version = Some(ver.clone());
                self.prefs.save();
                self.update_state = UpdateState::Idle;
                self.terminal_dock.update(cx, |d, cx| {
                    d.available_update_version = None;
                    cx.notify();
                });
                self.active_modal = None;
                self.toast(ToastKind::Info, format!("Skipped v{ver}"), None, cx);
                cx.notify();
            }
            ModalAction::OpenReleasesPage => {
                let _ = open::that(RELEASES_PAGE_URL);
            }
        }
    }

    fn render_active_viewport(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return div().size_full().into_any_element();
        };
        let theme = self.theme;
        let multi = self.active_contexts.len() > 1;
        let app_weak = cx.entity().downgrade();

        if let Some(h) = &tab.health {
            let weak = app_weak.clone();
            return h.update(cx, |view, cx| {
                view.render_view(
                    &theme,
                    window,
                    move |action, window, cx| {
                        let weak = weak.clone();
                        window.defer(cx, move |_window, cx| {
                            let _ = weak.update(cx, |app, cx| match action {
                                HealthAction::OpenList(path) => app.open_nav_path(&path, false, cx),
                                HealthAction::OpenDetail { context, namespace, name, path, subtab } => {
                                    if let Some(sp) = find_spec_by_path(&path, &app.crds) {
                                        app.open_detail(context, namespace, name, sp, subtab, false, cx);
                                    }
                                }
                                HealthAction::NamespacesChanged(nss) => {
                                    app.set_active_tab_namespaces(nss, cx);
                                }
                            });
                        });
                    },
                    cx,
                )
                .into_any_element()
            });
        }

        if let Some(r) = &tab.resources {
            let weak = app_weak.clone();
            return r.update(cx, |view, cx| {
                view.render_view(
                    &theme,
                    window,
                    move |action, window, cx| {
                        let weak = weak.clone();
                        window.defer(cx, move |_window, cx| {
                            let _ = weak.update(cx, |app, cx| match action {
                                ResourcesAction::NamespacesChanged(nss) => {
                                    app.set_active_tab_namespaces(nss, cx);
                                }
                                ResourcesAction::OpenPod { context, namespace, name } => {
                                    if let Some(sp) = find_spec_by_path("v1/Pod", &app.crds) {
                                        app.open_detail(context, namespace, name, sp, DetailSubTab::Overview, false, cx);
                                    }
                                }
                                ResourcesAction::Toast { title, message, is_error } => {
                                    app.toast(if is_error { ToastKind::Error } else { ToastKind::Success }, title, message, cx);
                                }
                            });
                        });
                    },
                    cx,
                )
                .into_any_element()
            });
        }

        if let Some(l) = &tab.list {
            let weak = app_weak.clone();
            let sb_w = self.sidebar.width_px;
            let top_off = if self.tabs.len() > 1 { 35.0 } else { 0.0 };
            return l.update(cx, |view, cx| {
                view.render_view(
                    multi,
                    sb_w,
                    top_off,
                    &theme,
                    window,
                    move |action, window, cx| {
                        let weak = weak.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = weak.update(cx, |app, cx| match action {
                                ListAction::OpenDetail { context, namespace, name, spec, subtab, new_tab } => {
                                    app.open_detail(context, namespace, name, spec, subtab, new_tab, cx);
                                }
                                ListAction::Delete(targets) => {
                                    app.active_modal = Some(ActiveModal::DeleteConfirm { targets });
                                    cx.notify();
                                }
                                ListAction::Scale { context, namespace, spec, name, replicas } => {
                                    app.modal_state.scale_value = replicas;
                                    app.active_modal = Some(ActiveModal::Scale { context, namespace, spec, name });
                                    cx.notify();
                                }
                                ListAction::Restart { context, namespace, spec, name } => {
                                    app.active_modal = Some(ActiveModal::ActionConfirm(
                                        PendingConfirmAction::Restart { context, namespace, spec, name },
                                    ));
                                    cx.notify();
                                }
                                ListAction::OpenShell { context, namespace, pod } => {
                                    if let Err(e) = app.terminal_dock.update(cx, |dock, cx| {
                                        dock.open_target(TerminalTarget::PodExec { context, namespace, pod, container: None }, window, cx)
                                    }) {
                                        app.toast(ToastKind::Error, "Pod shell failed", Some(format!("{e:#}")), cx);
                                    }
                                    cx.notify();
                                }
                                ListAction::OpenPortForward { context, namespace, kind, name } => {
                                    app.modal_state.pf_target_input.update(cx, |i, cx| i.set_value("80", cx));
                                    app.modal_state.pf_local_input.update(cx, |i, cx| i.set_value("0", cx));
                                    app.active_modal = Some(ActiveModal::PortForwards {
                                        prefill_ctx: context,
                                        prefill_ns: namespace,
                                        prefill_kind: kind,
                                        prefill_name: name,
                                        prefill_port: "80".to_string(),
                                    });
                                    cx.notify();
                                }
                                ListAction::Compare(left, right) => {
                                    app.open_in_new_tab(TabContent::Compare { left, right }, Vec::new(), true, cx);
                                }
                                ListAction::NamespacesChanged(nss) => {
                                    app.set_active_tab_namespaces(nss, cx);
                                }
                                ListAction::ColumnWidthsChanged { path, widths } => {
                                    if widths.is_empty() {
                                        app.prefs.column_widths.remove(&path);
                                    } else {
                                        app.prefs.column_widths.insert(path, widths);
                                    }
                                    app.prefs.save();
                                }
                                ListAction::HiddenColumnsChanged { path, hidden } => {
                                    if hidden.is_empty() {
                                        app.prefs.hidden_columns.remove(&path);
                                    } else {
                                        app.prefs.hidden_columns.insert(path, hidden);
                                    }
                                    app.prefs.save();
                                }
                                ListAction::SortChanged { path, column, ascending } => {
                                    app.prefs.table_sorts.insert(path, TableSortPref { column, ascending });
                                    app.prefs.save();
                                }
                                ListAction::Toast { title, message, is_error } => {
                                    app.toast(if is_error { ToastKind::Error } else { ToastKind::Success }, title, message, cx);
                                }
                            });
                        });
                    },
                    cx,
                )
                .into_any_element()
            });
        }

        if let Some(cmp) = &tab.compare {
            let weak = app_weak.clone();
            return cmp.update(cx, |view, cx| {
                view.render_view(
                    &theme,
                    move |action, window, cx| {
                        let weak = weak.clone();
                        window.defer(cx, move |_window, cx| {
                            let _ = weak.update(cx, |app, cx| match action {
                                CompareAction::OpenDetail(t) => {
                                    app.open_detail(t.context, t.namespace, t.name, t.spec, DetailSubTab::Overview, false, cx);
                                }
                                CompareAction::PrefsChanged(cmp_prefs) => {
                                    app.prefs.compare = cmp_prefs;
                                    app.prefs.save();
                                }
                            });
                        });
                    },
                    cx,
                )
                .into_any_element()
            });
        }

        if let Some(d) = &tab.detail {
            let weak = app_weak.clone();
            let log_prefs = self.prefs.log_viewer.clone();
            return d.update(cx, |view, cx| {
                view.render_view(
                    &log_prefs,
                    &theme,
                    window,
                    move |action, window, cx| {
                        let weak = weak.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = weak.update(cx, |app, cx| match action {
                                DetailAction::OpenList(path) => {
                                    app.open_nav_path(&path, false, cx);
                                }
                                DetailAction::OpenRelated { context, namespace, name, spec } => {
                                    app.open_detail(context, namespace, name, spec, DetailSubTab::Overview, false, cx);
                                }
                                DetailAction::OpenShell { context, namespace, pod, container } => {
                                    if let Err(e) = app.terminal_dock.update(cx, |dock, cx| {
                                        dock.open_target(TerminalTarget::PodExec { context, namespace, pod, container }, window, cx)
                                    }) {
                                        app.toast(ToastKind::Error, "Pod shell failed", Some(format!("{e:#}")), cx);
                                    }
                                    cx.notify();
                                }
                                DetailAction::OpenNodeShell { context, node } => {
                                    if let Err(e) = app.terminal_dock.update(cx, |dock, cx| {
                                        dock.open_target(TerminalTarget::NodeShell { context, node }, window, cx)
                                    }) {
                                        app.toast(ToastKind::Error, "Node shell failed", Some(format!("{e:#}")), cx);
                                    }
                                    cx.notify();
                                }
                                DetailAction::OpenPortForward { context, namespace, kind, name, port } => {
                                    app.modal_state.pf_target_input.update(cx, |i, cx| i.set_value(port.to_string(), cx));
                                    app.modal_state.pf_local_input.update(cx, |i, cx| i.set_value("0", cx));
                                    app.active_modal = Some(ActiveModal::PortForwards {
                                        prefill_ctx: context,
                                        prefill_ns: namespace,
                                        prefill_kind: kind,
                                        prefill_name: name,
                                        prefill_port: port.to_string(),
                                    });
                                    cx.notify();
                                }
                                DetailAction::Scale { context, namespace, spec, name, replicas } => {
                                    app.modal_state.scale_value = replicas;
                                    app.active_modal = Some(ActiveModal::Scale { context, namespace, spec, name });
                                    cx.notify();
                                }
                                DetailAction::Restart { context, namespace, spec, name } => {
                                    app.active_modal = Some(ActiveModal::ActionConfirm(
                                        PendingConfirmAction::Restart { context, namespace, spec, name },
                                    ));
                                    cx.notify();
                                }
                                DetailAction::ToggleCordon { context, name, unschedulable } => {
                                    app.active_modal = Some(ActiveModal::ActionConfirm(
                                        PendingConfirmAction::ToggleCordon { context, name, unschedulable },
                                    ));
                                    cx.notify();
                                }
                                DetailAction::TriggerCronJob { context, namespace, name } => {
                                    app.active_modal = Some(ActiveModal::ActionConfirm(
                                        PendingConfirmAction::TriggerCronJob { context, namespace, name },
                                    ));
                                    cx.notify();
                                }
                                DetailAction::ToggleCronJobSuspend { context, namespace, name, suspend } => {
                                    app.active_modal = Some(ActiveModal::ActionConfirm(
                                        PendingConfirmAction::ToggleCronJobSuspend { context, namespace, name, suspend },
                                    ));
                                    cx.notify();
                                }
                                DetailAction::DrainNode { context, name } => {
                                    app.active_modal = Some(ActiveModal::ActionConfirm(
                                        PendingConfirmAction::DrainNode { context, name },
                                    ));
                                    cx.notify();
                                }
                                DetailAction::HelmRollback { context, namespace, name, revision } => {
                                    app.active_modal = Some(ActiveModal::ActionConfirm(
                                        PendingConfirmAction::HelmRollback { context, namespace, name, revision },
                                    ));
                                    cx.notify();
                                }
                                DetailAction::HelmUninstall { context, namespace, name } => {
                                    app.active_modal = Some(ActiveModal::ActionConfirm(
                                        PendingConfirmAction::HelmUninstall { context, namespace, name },
                                    ));
                                    cx.notify();
                                }
                                DetailAction::Reconcile { context, namespace, spec, name } => {
                                    app.active_modal = Some(ActiveModal::ActionConfirm(
                                        PendingConfirmAction::Reconcile { context, namespace, spec, name },
                                    ));
                                    cx.notify();
                                }
                                DetailAction::Delete { context, namespace, spec, name } => {
                                    app.active_modal = Some(ActiveModal::DeleteConfirm {
                                        targets: vec![DeleteTarget { context, namespace, spec, name }],
                                    });
                                    cx.notify();
                                }
                                DetailAction::Toast { title, message, is_error } => {
                                    app.toast(if is_error { ToastKind::Error } else { ToastKind::Success }, title, message, cx);
                                }
                                DetailAction::SaveLogViewerState {
                                    format,
                                    timestamp,
                                    line_wrap,
                                    show_histogram,
                                    search_mode,
                                    regex,
                                    case_sensitive,
                                    time_range,
                                } => {
                                    app.prefs.log_viewer.format = format;
                                    app.prefs.log_viewer.timestamp = timestamp;
                                    app.prefs.log_viewer.line_wrap = line_wrap;
                                    app.prefs.log_viewer.show_histogram = show_histogram;
                                    app.prefs.log_viewer.search_mode = search_mode;
                                    app.prefs.log_viewer.regex = regex;
                                    app.prefs.log_viewer.case_sensitive = case_sensitive;
                                    app.prefs.log_viewer.time_range = time_range;
                                    app.prefs.save();
                                }
                                DetailAction::SaveLabelsCollapsed { kind, collapsed } => {
                                    app.prefs.detail_labels_collapsed.insert(kind, collapsed);
                                    app.prefs.save();
                                }
                            });
                        });
                    },
                    cx,
                )
                .into_any_element()
            });
        }

        div().size_full().into_any_element()
    }
}

impl Render for SkiffApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active_pf_count = self.port_forwards.active_count();
        let connected_clusters = self.active_contexts.len();
        self.terminal_dock.update(cx, |d, _| {
            d.active_port_forwards = active_pf_count;
            d.connected_clusters = connected_clusters;
        });

        let main_area = match self.route {
            Route::Home => {
                let contexts = self.contexts.clone();
                let dups = self.duplicate_contexts.clone();
                let prefs = self.prefs.clone();
                let weak = cx.entity().downgrade();
                self.home_view.update(cx, |hv, cx| {
                    hv.render_home(
                        &contexts,
                        &dups,
                        &prefs,
                        &theme,
                        window,
                        move |action, window, cx| {
                            let weak = weak.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = weak.update(cx, |app, cx| app.handle_home_action(action, window, cx));
                            });
                        },
                        cx,
                    )
                    .into_any_element()
                })
            }
            Route::Explorer => {
                let viewport = self.render_active_viewport(window, cx);
                let all_contexts = self.contexts.clone();
                let pfs = self.port_forwards.list();
                let tab_contents: Vec<TabContent> = self.tabs.iter().map(|t| t.current_content().clone()).collect();
                let can_back = self.tabs.get(self.active_tab_idx).map(|t| t.history_idx > 0).unwrap_or(false);
                let can_fwd = self.tabs.get(self.active_tab_idx).map(|t| t.history_idx + 1 < t.history.len()).unwrap_or(false);
                let weak = cx.entity().downgrade();
                render_explorer_shell(
                    &self.sidebar,
                    &self.active_contexts,
                    &all_contexts,
                    &self.crds,
                    &pfs,
                    &self.prefs,
                    &tab_contents,
                    self.active_tab_idx,
                    can_back,
                    can_fwd,
                    &theme,
                    viewport,
                    move |action, window, cx| {
                        let weak = weak.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = weak.update(cx, |app, cx| app.handle_sidebar_action(action, window, cx));
                        });
                    },
                    cx,
                )
                .into_any_element()
            }
        };

        let modal_el = self.active_modal.clone().map(|modal| {
            let pfs = self.port_forwards.list();
            let weak = cx.entity().downgrade();
            render_modal_overlay(
                &modal,
                &self.modal_state,
                &self.prefs,
                &self.contexts,
                &self.crds,
                &pfs,
                &self.active_contexts,
                &self.update_state,
                &theme,
                move |action, window, cx| {
                    let weak = weak.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = weak.update(cx, |app, cx| app.handle_modal_action(action, window, cx));
                    });
                },
                cx,
            )
            .into_any_element()
        });

        let toasts_el = (!self.toasts.is_empty()).then(|| {
            let mut col = div()
                .absolute()
                .bottom(px(42.0))
                .right(px(16.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .w(px(300.0));
            for t in &self.toasts {
                let (border, icon, color) = match t.kind {
                    ToastKind::Success => (theme.success_border_subtle, "icons/check.svg", theme.success_icon),
                    ToastKind::Error => (theme.danger_border_subtle, "icons/x.svg", theme.danger_icon),
                    ToastKind::Info => (theme.brand_800, "icons/activity.svg", theme.brand_400),
                };
                col = col.child(
                    div()
                        .p(px(10.0))
                        .rounded(px(8.0))
                        .bg(theme.bg_card)
                        .border_1()
                        .border_color(border)
                        .shadow_md()
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .child(icon_svg(icon, 14.0, color))
                        .child(
                            div().flex().flex_col().gap(px(2.0)).min_w_0()
                                .child(div().text_size(px(12.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_strong).child(t.title.clone()))
                                .when_some(t.message.clone(), |el, m| {
                                    el.child(div().text_size(px(11.0)).text_color(theme.text_subtle).child(m))
                                }),
                        )
                        .with_animation(
                            gpui::SharedString::from(format!("toast-in-{}", t.id)),
                            Animation::new(Duration::from_millis(190)).with_easing(ease_out_quint()),
                            |el, prog| el.opacity(prog).mt(px((1.0 - prog) * 8.0)),
                        ),
                );
            }
            col
        });

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .font_family(crate::theme::UI_FONT)
            .bg(theme.bg_default)
            .text_color(theme.text_default)
            .key_context("SkiffApp")
            .track_focus(&self.focus_handle)
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, window, cx| {
                let left_held = ev.pressed_button == Some(MouseButton::Left);
                if this.sidebar.dragging_resize {
                    if left_held {
                        let dx = f32::from(ev.position.x) - this.sidebar.drag_start_x;
                        this.sidebar.width_px = (this.sidebar.drag_start_w + dx).clamp(176.0, 380.0);
                    } else {
                        this.sidebar.dragging_resize = false;
                    }
                    cx.notify();
                }
                if this.terminal_dock.read(cx).is_dragging_resize() {
                    if left_held {
                        let y = f32::from(ev.position.y);
                        this.terminal_dock.update(cx, |d, cx| d.handle_window_resize_move(y, window, cx));
                    } else {
                        this.terminal_dock.update(cx, |d, _| d.end_resize());
                        cx.notify();
                    }
                }
                if this.terminal_dock.read(cx).is_selecting() {
                    if left_held {
                        let pos = ev.position;
                        this.terminal_dock.update(cx, |d, cx| d.handle_window_selection_move(pos, cx));
                    } else {
                        this.terminal_dock.update(cx, |d, cx| d.end_selection(cx));
                    }
                }
                if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                    if let Some(list) = &tab.list {
                        if list.read(cx).is_dragging_col() {
                            if left_held {
                                let x = f32::from(ev.position.x);
                                list.update(cx, |l, cx| l.handle_window_col_resize_move(x, cx));
                            } else {
                                list.update(cx, |l, cx| l.end_col_resize(cx));
                            }
                        }
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.sidebar.dragging_resize {
                    this.sidebar.dragging_resize = false;
                    this.prefs.sidebar_width = this.sidebar.width_px;
                    this.prefs.save();
                }
                if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                    if let Some(list) = &tab.list {
                        if list.read(cx).is_dragging_col() {
                            list.update(cx, |l, cx| l.end_col_resize(cx));
                        }
                    }
                }
                let was_resizing_term = this.terminal_dock.read(cx).is_dragging_resize();
                this.terminal_dock.update(cx, |d, cx| {
                    d.end_resize();
                    d.end_selection(cx);
                });
                if was_resizing_term {
                    this.prefs.terminal_height = this.terminal_dock.read(cx).height_px();
                    this.prefs.save();
                }
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.sidebar.dragging_resize {
                    this.sidebar.dragging_resize = false;
                    this.prefs.sidebar_width = this.sidebar.width_px;
                    this.prefs.save();
                }
                if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                    if let Some(list) = &tab.list {
                        if list.read(cx).is_dragging_col() {
                            list.update(cx, |l, cx| l.end_col_resize(cx));
                        }
                    }
                }
                let was_resizing_term = this.terminal_dock.read(cx).is_dragging_resize();
                this.terminal_dock.update(cx, |d, cx| {
                    d.end_resize();
                    d.end_selection(cx);
                });
                if was_resizing_term {
                    this.prefs.terminal_height = this.terminal_dock.read(cx).height_px();
                    this.prefs.save();
                }
            }))
            .on_key_down(cx.listener(Self::handle_global_key))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
                if this.route == Route::Explorer {
                    this.handle_sidebar_action(SidebarAction::OpenCommandPalette, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenCreateResource, window, cx| {
                if this.route == Route::Explorer {
                    this.handle_sidebar_action(SidebarAction::OpenCreateResource, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DuplicateTab, _, cx| {
                if this.route == Route::Explorer {
                    this.duplicate_active_tab(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                if this.route == Route::Explorer {
                    this.close_tab(this.active_tab_idx, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| {
                if this.route == Route::Explorer && this.tabs.len() > 1 {
                    let next = (this.active_tab_idx + 1) % this.tabs.len();
                    this.switch_to_tab(next, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PrevTab, _, cx| {
                if this.route == Route::Explorer && this.tabs.len() > 1 {
                    let prev = (this.active_tab_idx + this.tabs.len() - 1) % this.tabs.len();
                    this.switch_to_tab(prev, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &TabBack, _, cx| {
                if this.route == Route::Explorer {
                    this.go_back(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &TabForward, _, cx| {
                if this.route == Route::Explorer {
                    this.go_forward(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &GoHomeAction, _, cx| {
                if this.route == Route::Explorer {
                    this.route = Route::Home;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                if this.route == Route::Home {
                    this.home_view.update(cx, |h, cx| h.focus_search(window, cx));
                } else if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                    if let Some(l) = &tab.list {
                        l.update(cx, |v, cx| v.focus_filter(window, cx));
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &RefreshActive, _, cx| {
                if this.route == Route::Home {
                    let (ctxs, dups) = load_contexts_with_duplicates(this.prefs.kubeconfigs.as_deref());
                    this.contexts = ctxs;
                    this.duplicate_contexts = dups;
                    this.pool.update_contexts(&this.contexts);
                    this.toast(ToastKind::Info, format!("Loaded {} contexts", this.contexts.len()), None, cx);
                } else if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                    if let Some(h) = &tab.health {
                        h.update(cx, |v, cx| v.refresh(cx));
                    } else if let Some(r) = &tab.resources {
                        r.update(cx, |v, cx| v.refresh_metrics_manual(cx));
                    } else if let Some(l) = &tab.list {
                        let supports_m = ResourceListView::supports_metrics(&l.read(cx).spec.kind);
                        l.update(cx, |v, cx| {
                            if supports_m {
                                v.refresh_metrics_manual(cx);
                            } else {
                                v.restart_watch(cx);
                            }
                        });
                    } else if let Some(d) = &tab.detail {
                        let supports_m = ResourceDetailView::supports_metrics(&d.read(cx).spec.kind);
                        d.update(cx, |v, cx| {
                            if supports_m {
                                v.refresh_metrics_manual(cx);
                            } else {
                                v.refresh(cx);
                            }
                        });
                    } else if let Some(c) = &tab.compare {
                        c.update(cx, |v, cx| v.refresh(cx));
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleTerminal, window, cx| {
                let ctx = this.active_contexts.first().cloned();
                if let Err(e) = this.terminal_dock.update(cx, |d, cx| d.toggle(ctx, window, cx)) {
                    this.toast(ToastKind::Error, "Terminal failed", Some(format!("{e:#}")), cx);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.active_modal = Some(ActiveModal::Settings(SettingsTab::General));
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenShortcuts, _, cx| {
                this.active_modal = Some(ActiveModal::Shortcuts);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CheckForUpdatesAction, _, cx| {
                this.active_modal = Some(ActiveModal::Update);
                this.trigger_update_check(true, cx);
            }))
            .on_action(cx.listener(|this, _: &SwitchTab1, _, cx| this.switch_to_tab(0, cx)))
            .on_action(cx.listener(|this, _: &SwitchTab2, _, cx| this.switch_to_tab(1, cx)))
            .on_action(cx.listener(|this, _: &SwitchTab3, _, cx| this.switch_to_tab(2, cx)))
            .on_action(cx.listener(|this, _: &SwitchTab4, _, cx| this.switch_to_tab(3, cx)))
            .on_action(cx.listener(|this, _: &SwitchTab5, _, cx| this.switch_to_tab(4, cx)))
            .on_action(cx.listener(|this, _: &SwitchTab6, _, cx| this.switch_to_tab(5, cx)))
            .on_action(cx.listener(|this, _: &SwitchTab7, _, cx| this.switch_to_tab(6, cx)))
            .on_action(cx.listener(|this, _: &SwitchTab8, _, cx| this.switch_to_tab(7, cx)))
            .on_action(cx.listener(|this, _: &SwitchTab9, _, cx| this.switch_to_tab(8, cx)))
            .on_action(|_: &QuitApp, _, cx| {
                cx.quit();
            })
            .child(div().flex_1().min_h_0().w_full().child(main_area))
            .child(self.terminal_dock.clone())
            .when_some(modal_el, |el, m| el.child(m))
            .when_some(toasts_el, |el, t| el.child(t))
    }
}

fn capture_window_bounds(window: &Window) -> Option<WindowBoundsState> {
    let wb = window.window_bounds();
    let (b, maximized) = match wb {
        WindowBounds::Windowed(b) => (b, window.is_maximized()),
        WindowBounds::Maximized(b) => (b, true),
        WindowBounds::Fullscreen(b) => (b, false),
    };
    let w = f32::from(b.size.width);
    let h = f32::from(b.size.height);
    if w < 300.0 || h < 200.0 {
        return None;
    }
    Some(WindowBoundsState {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        width: w,
        height: h,
        maximized,
    })
}

fn restored_window_bounds(cx: &App) -> WindowBounds {
    let default_bounds = || WindowBounds::Windowed(Bounds::centered(None, size(px(1400.0), px(880.0)), cx));
    let Some(ws) = Preferences::load().window_state else {
        return default_bounds();
    };
    if ws.width < 600.0 || ws.height < 420.0 {
        return default_bounds();
    }
    let rect = Bounds {
        origin: point(px(ws.x), px(ws.y)),
        size: size(px(ws.width), px(ws.height)),
    };
    // Ensure saved window intersects at least one currently attached display (guards unplugged monitors)
    let displays = cx.displays();
    let visible_on_any = displays.is_empty()
        || displays.iter().any(|d| {
            let db = d.bounds();
            let rx2 = ws.x + ws.width;
            let ry2 = ws.y + ws.height;
            let dx1 = f32::from(db.origin.x);
            let dy1 = f32::from(db.origin.y);
            let dx2 = dx1 + f32::from(db.size.width);
            let dy2 = dy1 + f32::from(db.size.height);
            rx2 > dx1 + 60.0 && ws.x < dx2 - 60.0 && ry2 > dy1 + 40.0 && ws.y < dy2 - 40.0
        });
    if !visible_on_any {
        return default_bounds();
    }
    if ws.maximized {
        WindowBounds::Maximized(rect)
    } else {
        WindowBounds::Windowed(rect)
    }
}

fn open_main_window(cx: &mut App) {
    let window_bounds = restored_window_bounds(cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(window_bounds),
            titlebar: Some(TitlebarOptions {
                title: Some("Skiff".into()),
                appears_transparent: cfg!(target_os = "macos"),
                traffic_light_position: if cfg!(target_os = "macos") {
                    Some(point(px(14.0), px(14.0)))
                } else {
                    None
                },
            }),
            app_owns_titlebar_drag: cfg!(target_os = "macos"),
            ..Default::default()
        },
        |window, cx| {
            #[cfg(target_os = "macos")]
            window.on_window_should_close(cx, |window, cx| {
                if cx.windows().len() <= 1 && !window.is_fullscreen() {
                    // Hide the last window to the Dock instead of tearing down NSWindow:
                    // preserves active tabs/caches/terminals for instant restore and avoids
                    // gpui 0.3's close_window -> windowDidResignKey race ("window not found").
                    cx.hide();
                    return false;
                }
                // For secondary (or fullscreen) windows: resign key while the window is still
                // registered, then close via `remove_window()` (which clears the NSWindow delegate
                // before closing) so no stale active-status callback logs "window not found".
                let closing = window.window_handle();
                if let Some(other) = cx
                    .windows()
                    .into_iter()
                    .find(|w| w.window_id() != closing.window_id())
                {
                    let _ = other.update(cx, |_, w, _| w.activate_window());
                }
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                    let _ = closing.update(cx, |_, window, _| {
                        window.remove_window();
                    });
                })
                .detach();
                false
            });
            cx.new(|cx| SkiffApp::new(window, cx))
        },
    )
    .detach_and_log_err(cx);
}

pub fn run_app() {
    let app = application().with_assets(Assets);
    // On macOS, clicking the Dock icon or relaunching after closing all windows with `x`
    // invokes applicationShouldHandleReopen; open a new window if none are visible.
    app.on_reopen(|cx| {
        if let Some(window) = cx.windows().first().copied() {
            let _ = window.update(cx, |_, window, _| window.activate_window());
        } else {
            open_main_window(cx);
        }
        cx.activate(true);
    });

    app.run(|cx: &mut App| {
        if let Err(e) = cx.text_system().add_fonts(crate::assets::embedded_fonts()) {
            tracing::warn!("Failed to load embedded fonts: {e:#}");
        }
        register_input_keybindings(cx);

        // Global actions that must remain active even when all windows are closed
        cx.on_action(|_: &NewWindow, cx| {
            open_main_window(cx);
            cx.activate(true);
        });
        cx.on_action(|_: &QuitApp, cx| {
            cx.quit();
        });

        #[cfg(not(target_os = "macos"))]
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        #[cfg(target_os = "macos")]
        cx.bind_keys([
            KeyBinding::new("cmd-n", NewWindow, None),
            KeyBinding::new("cmd-k", OpenCommandPalette, None),
            KeyBinding::new("cmd-shift-c", OpenCreateResource, None),
            KeyBinding::new("cmd-t", DuplicateTab, None),
            KeyBinding::new("cmd-w", CloseTab, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PrevTab, None),
            KeyBinding::new("cmd-[", TabBack, None),
            KeyBinding::new("cmd-left", TabBack, None),
            KeyBinding::new("cmd-]", TabForward, None),
            KeyBinding::new("cmd-right", TabForward, None),
            KeyBinding::new("cmd-o", GoHomeAction, None),
            KeyBinding::new("cmd-f", FocusSearch, None),
            KeyBinding::new("cmd-r", RefreshActive, None),
            KeyBinding::new("cmd-`", ToggleTerminal, None),
            KeyBinding::new("cmd-,", OpenSettings, None),
            KeyBinding::new("cmd-/", OpenShortcuts, None),
            KeyBinding::new("cmd-1", SwitchTab1, None),
            KeyBinding::new("cmd-2", SwitchTab2, None),
            KeyBinding::new("cmd-3", SwitchTab3, None),
            KeyBinding::new("cmd-4", SwitchTab4, None),
            KeyBinding::new("cmd-5", SwitchTab5, None),
            KeyBinding::new("cmd-6", SwitchTab6, None),
            KeyBinding::new("cmd-7", SwitchTab7, None),
            KeyBinding::new("cmd-8", SwitchTab8, None),
            KeyBinding::new("cmd-9", SwitchTab9, None),
            KeyBinding::new("cmd-q", QuitApp, None),
        ]);
        #[cfg(not(target_os = "macos"))]
        cx.bind_keys([
            KeyBinding::new("ctrl-n", NewWindow, None),
            KeyBinding::new("ctrl-k", OpenCommandPalette, None),
            KeyBinding::new("ctrl-shift-n", OpenCreateResource, None),
            KeyBinding::new("ctrl-t", DuplicateTab, None),
            KeyBinding::new("ctrl-w", CloseTab, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PrevTab, None),
            KeyBinding::new("alt-left", TabBack, None),
            KeyBinding::new("ctrl-[", TabBack, None),
            KeyBinding::new("alt-right", TabForward, None),
            KeyBinding::new("ctrl-]", TabForward, None),
            KeyBinding::new("ctrl-o", GoHomeAction, None),
            KeyBinding::new("ctrl-f", FocusSearch, None),
            KeyBinding::new("ctrl-r", RefreshActive, None),
            KeyBinding::new("ctrl-`", ToggleTerminal, None),
            KeyBinding::new("ctrl-,", OpenSettings, None),
            KeyBinding::new("ctrl-/", OpenShortcuts, None),
            KeyBinding::new("ctrl-1", SwitchTab1, None),
            KeyBinding::new("ctrl-2", SwitchTab2, None),
            KeyBinding::new("ctrl-3", SwitchTab3, None),
            KeyBinding::new("ctrl-4", SwitchTab4, None),
            KeyBinding::new("ctrl-5", SwitchTab5, None),
            KeyBinding::new("ctrl-6", SwitchTab6, None),
            KeyBinding::new("ctrl-7", SwitchTab7, None),
            KeyBinding::new("ctrl-8", SwitchTab8, None),
            KeyBinding::new("ctrl-9", SwitchTab9, None),
            KeyBinding::new("ctrl-q", QuitApp, None),
        ]);

        cx.set_menus(vec![
            Menu {
                name: "Skiff".into(),
                items: vec![
                    MenuItem::action("New Window", NewWindow),
                    MenuItem::separator(),
                    MenuItem::action("Settings…", OpenSettings),
                    MenuItem::action("Check for Updates…", CheckForUpdatesAction),
                    MenuItem::action("Keyboard Shortcuts", OpenShortcuts),
                    MenuItem::separator(),
                    MenuItem::action("Quit Skiff", QuitApp),
                ],
                disabled: false,
            },
            Menu {
                name: "View".into(),
                items: vec![
                    MenuItem::action("Context Selector", GoHomeAction),
                    MenuItem::action("Command Palette…", OpenCommandPalette),
                    MenuItem::action("Create Resource…", OpenCreateResource),
                    MenuItem::separator(),
                    MenuItem::action("Back", TabBack),
                    MenuItem::action("Forward", TabForward),
                    MenuItem::action("Duplicate Tab", DuplicateTab),
                    MenuItem::action("Close Tab", CloseTab),
                    MenuItem::separator(),
                    MenuItem::action("Toggle Terminal", ToggleTerminal),
                ],
                disabled: false,
            },
        ]);

        open_main_window(cx);
        cx.activate(true);
    });
}
