use crate::k8s::contexts::{KubeContextInfo, discover_kubeconfig_paths};
use crate::k8s::portforward::PortForwardEntry;
use crate::k8s::resources::{CrdSpec, ResourceItem, ResourceSpec, nav_groups_with_crds, resource_aliases};
use crate::preferences::{
    InitialView, MetricsRefreshInterval, Preferences, StartupBehaviour, Workspace,
};
use crate::theme::{ThemeMode, ThemePalette};
use crate::ui::code_editor::CodeEditor;
use crate::ui::components::{
    btn_danger, btn_ghost, btn_outline, btn_primary, chip, context_pill, icon_svg, key_hint, status_dot,
};
use crate::ui::text_input::TextInput;
use crate::updater::{CURRENT_VERSION, UpdateState};
use crate::views::types::{
    ActiveModal, DeleteTarget, DetailSubTab, PendingConfirmAction, SettingsTab, YAML_TEMPLATES,
    spec_icon,
};
use gpui::{Animation, AnimationExt, ClipboardItem, Context, Entity, div, ease_out_quint, prelude::*, px};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone)]
pub enum ModalAction {
    Close,
    NavigatePath(String),
    EnterPaletteScope(ResourceSpec),
    ExitPaletteScope,
    OpenScopedInstance {
        context: String,
        namespace: Option<String>,
        name: String,
        spec: ResourceSpec,
    },
    GoHome,
    OpenTerminal,
    OpenCreateResource,
    OpenPortForwards,
    OpenSettings,
    OpenShortcuts,
    ApplyCreateYaml { context: String, yaml: String },
    StartPortForward { context: String, namespace: String, kind: String, name: String, local_port: u16, target_port: u16 },
    StopPortForward(String),
    ConfirmScale { context: String, namespace: String, spec: ResourceSpec, name: String, replicas: i32 },
    ConfirmAction(PendingConfirmAction),
    ConfirmDelete(Vec<DeleteTarget>),
    UnlockContexts(Vec<String>),
    SaveWorkspace { id: Option<String>, name: String, contexts: Vec<String> },
    SetTheme(ThemeMode),
    SetInitialView(InitialView),
    SetStartupBehaviour(StartupBehaviour),
    SetMetricsRefreshInterval(MetricsRefreshInterval),
    SetLogFontSize(f32),
    SetLogFontFamily(String),
    SetTerminalFontSize(f32),
    SetTerminalFontFamily(String),
    SelectSettingsTab(SettingsTab),
    SelectEditingContext(String),
    SaveContextMeta { context: String, alias: String, tags_csv: String },
    SetContextColor { context: String, color: Option<usize> },
    ToggleContextLock(String),
    AddKubeconfigPath(String),
    RemoveKubeconfigPath(String),
    ResetKubeconfigPaths,
    RevealPath(PathBuf),
    EditWorkspaceFromSettings(Workspace),
    DeleteWorkspaceFromSettings(String),
    SetAutoCheckUpdates(bool),
    CheckForUpdates,
    OpenUpdateModal,
    StartUpdateInstall,
    SkipUpdateVersion(String),
    OpenReleasesPage,
}

pub struct ModalState {
    pub cmd_input: Entity<TextInput>,
    pub cmd_selected_idx: usize,
    pub cmd_scope: Option<ResourceSpec>,
    pub cmd_scope_items: Vec<ResourceItem>,
    pub cmd_scope_loading: bool,
    pub create_editor: Entity<CodeEditor>,
    pub pf_local_input: Entity<TextInput>,
    pub pf_target_input: Entity<TextInput>,
    pub ws_name_input: Entity<TextInput>,
    pub ctx_alias_input: Entity<TextInput>,
    pub ctx_tags_input: Entity<TextInput>,
    pub kubeconfig_path_input: Entity<TextInput>,
    pub log_font_family_input: Entity<TextInput>,
    pub term_font_family_input: Entity<TextInput>,
    pub editing_context: Option<String>,
    pub scale_value: i32,
}

impl ModalState {
    pub fn new(prefs: &Preferences, theme: ThemePalette, cx: &mut Context<crate::views::app::SkiffApp>) -> Self {
        let log_ff = prefs.log_viewer.font_family.clone();
        let term_ff = prefs.terminal.font_family.clone();
        Self {
            cmd_input: cx.new(|cx| TextInput::new("Type a command or resource…", theme, cx)),
            cmd_selected_idx: 0,
            cmd_scope: None,
            cmd_scope_items: Vec::new(),
            cmd_scope_loading: false,
            create_editor: cx.new(|cx| {
                let mut ed = CodeEditor::new(YAML_TEMPLATES[0].1, theme, cx);
                ed.borderless = true;
                ed
            }),
            pf_local_input: cx.new(|cx| TextInput::new("Auto (0)", theme, cx)),
            pf_target_input: cx.new(|cx| TextInput::new("80", theme, cx)),
            ws_name_input: cx.new(|cx| TextInput::new("Workspace name…", theme, cx)),
            ctx_alias_input: cx.new(|cx| TextInput::new("Display alias (optional)…", theme, cx)),
            ctx_tags_input: cx.new(|cx| TextInput::new("prod, us-east, team-a", theme, cx)),
            kubeconfig_path_input: cx.new(|cx| TextInput::new("/path/to/kubeconfig", theme, cx)),
            log_font_family_input: cx.new(|cx| {
                let mut ti = TextInput::new("e.g. JetBrains Mono, Menlo, Fira Code", theme, cx);
                ti.set_value(log_ff, cx);
                ti
            }),
            term_font_family_input: cx.new(|cx| {
                let mut ti = TextInput::new("e.g. JetBrains Mono, Menlo, Fira Code", theme, cx);
                ti.set_value(term_ff, cx);
                ti
            }),
            editing_context: None,
            scale_value: 1,
        }
    }

    pub fn sync_theme(&self, theme: ThemePalette, cx: &mut Context<crate::views::app::SkiffApp>) {
        self.cmd_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.create_editor.update(cx, |e, cx| { e.theme = theme; cx.notify(); });
        self.pf_local_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.pf_target_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.ws_name_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.ctx_alias_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.ctx_tags_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.kubeconfig_path_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.log_font_family_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.term_font_family_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_modal_overlay(
    modal: &ActiveModal,
    state: &ModalState,
    prefs: &Preferences,
    all_contexts: &[KubeContextInfo],
    crds: &[CrdSpec],
    port_forwards: &[PortForwardEntry],
    active_contexts: &[String],
    update_state: &UpdateState,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_bg = on_action.clone();
    let card_w = match modal {
        ActiveModal::Settings(_) => 820.0,
        ActiveModal::CreateResource { .. } => 780.0,
        ActiveModal::PortForwards { .. } => 620.0,
        ActiveModal::CommandPalette => 576.0,
        ActiveModal::Shortcuts | ActiveModal::Update => 560.0,
        _ => 480.0,
    };
    let modal_kind_id: u64 = match modal {
        ActiveModal::CommandPalette => 1,
        ActiveModal::CreateResource { .. } => 2,
        ActiveModal::PortForwards { .. } => 3,
        ActiveModal::Scale { .. } => 4,
        ActiveModal::ActionConfirm(_) => 5,
        ActiveModal::DeleteConfirm { .. } => 6,
        ActiveModal::WorkspaceEditor { .. } => 7,
        ActiveModal::Settings(_) => 8,
        ActiveModal::Shortcuts => 9,
        ActiveModal::Update => 10,
    };

    let inner = match modal {
        ActiveModal::CommandPalette => render_command_palette(state, crds, theme, on_action.clone(), cx).into_any_element(),
        ActiveModal::CreateResource { target_context, selected_template } => {
            render_create_resource(state, target_context, selected_template, active_contexts, theme, on_action.clone(), cx).into_any_element()
        }
        ActiveModal::PortForwards { prefill_ctx, prefill_ns, prefill_kind, prefill_name, prefill_port } => {
            render_port_forwards(state, port_forwards, prefill_ctx, prefill_ns, prefill_kind, prefill_name, prefill_port, theme, on_action.clone(), cx).into_any_element()
        }
        ActiveModal::Scale { context, namespace, spec, name, .. } => {
            render_scale_modal(state, prefs, context, namespace, spec, name, theme, on_action.clone(), cx).into_any_element()
        }
        ActiveModal::ActionConfirm(action) => {
            render_action_confirm(action, prefs, theme, on_action.clone(), cx).into_any_element()
        }
        ActiveModal::DeleteConfirm { targets } => {
            render_delete_confirm(targets, prefs, theme, on_action.clone(), cx).into_any_element()
        }
        ActiveModal::WorkspaceEditor { existing, contexts } => {
            render_workspace_editor(state, existing.as_ref().map(|w| w.id.clone()), contexts, theme, on_action.clone(), cx).into_any_element()
        }
        ActiveModal::Settings(tab) => render_settings(*tab, state, prefs, all_contexts, update_state, theme, on_action.clone(), cx).into_any_element(),
        ActiveModal::Shortcuts => render_shortcuts(theme, on_action.clone(), cx).into_any_element(),
        ActiveModal::Update => render_update_modal(update_state, theme, on_action.clone(), cx).into_any_element(),
    };

    div()
        .id("modal-backdrop")
        .absolute()
        .inset_0()
        .bg(theme.bg_overlay)
        .flex()
        .items_center()
        .justify_center()
        .on_click(cx.listener(move |_, _, window, cx| {
            oa_bg(ModalAction::Close, window, cx);
        }))
        .child(
            div()
                .id("modal-dialog")
                .w(px(card_w))
                .max_h(px(660.0))
                .bg(theme.bg_default)
                .border_1()
                .border_color(theme.border_default)
                .rounded(px(8.0))
                .shadow_lg()
                .overflow_hidden()
                .flex()
                .flex_col()
                .on_click(|_, _, cx| {
                    cx.stop_propagation();
                })
                .child(inner)
                .with_animation(
                    ("modal-dialog-in", modal_kind_id),
                    Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
                    |el, t| el.opacity(t).mt(px((1.0 - t) * 10.0)),
                ),
        )
        .with_animation(
            ("modal-bg-in", modal_kind_id),
            Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()),
            |el, t| el.opacity(t),
        )
}

pub struct PaletteEntry {
    pub icon: &'static str,
    pub label: String,
    pub category: String,
    pub shortcut: Option<&'static str>,
    pub tab_spec: Option<ResourceSpec>,
    pub action: ModalAction,
}

pub fn command_palette_entries(query: &str, crds: &[CrdSpec]) -> Vec<PaletteEntry> {
    let q = query.trim().to_lowercase();
    let p = crate::theme::PRIMARY_KEY_LABEL;
    let mut entries: Vec<(PaletteEntry, String)> = vec![
        (
            PaletteEntry {
                icon: "icons/activity.svg",
                label: "Health Overview".into(),
                category: "Overview".into(),
                shortcut: Some("G O"),
                tab_spec: None,
                action: ModalAction::NavigatePath("health".into()),
            },
            "cluster overview workloads overview".into(),
        ),
        (
            PaletteEntry {
                icon: "icons/cpu.svg",
                label: "Resources Overview".into(),
                category: "Overview".into(),
                shortcut: Some("G R"),
                tab_spec: None,
                action: ModalAction::NavigatePath("resources".into()),
            },
            "metrics utilization cpu memory".into(),
        ),
    ];

    for g in nav_groups_with_crds(crds) {
        for item in g.items {
            let aliases = resource_aliases(&item.kind).join(" ");
            let tab_spec = (!item.is_helm_virtual).then(|| item.clone());
            entries.push((
                PaletteEntry {
                    icon: spec_icon(&item.kind),
                    label: item.title.clone(),
                    category: g.label.to_string(),
                    shortcut: item.shortcut,
                    tab_spec,
                    action: ModalAction::NavigatePath(item.path.clone()),
                },
                format!("{} {}", item.kind.to_lowercase(), aliases),
            ));
        }
    }
    for crd in crds.iter().take(60) {
        let sp = crd.to_resource_spec();
        entries.push((
            PaletteEntry {
                icon: "icons/puzzle.svg",
                label: crd.kind.clone(),
                category: crd.group.clone(),
                shortcut: None,
                tab_spec: Some(sp),
                action: ModalAction::NavigatePath(crd.path()),
            },
            crd.plural.to_lowercase(),
        ));
    }

    let settings_sc = if p == "⌘" { "⌘ ," } else { "Ctrl ," };
    let shortcuts_sc = if p == "⌘" { "⌘ /" } else { "Ctrl /" };
    let actions_list: &[(&'static str, &str, &str, Option<&'static str>, &str, ModalAction)] = &[
        ("icons/plus.svg", "Create Resource", "Action", None, "apply yaml manifest new", ModalAction::OpenCreateResource),
        ("icons/terminal.svg", "Open Terminal", "Action", None, "shell console pty", ModalAction::OpenTerminal),
        ("icons/plug.svg", "Port Forwards", "Action", None, "pf tunnel localhost", ModalAction::OpenPortForwards),
        ("icons/settings.svg", "Preferences", "Action", Some(settings_sc), "settings options config", ModalAction::OpenSettings),
        ("icons/keyboard.svg", "Keyboard Shortcuts", "Action", Some(shortcuts_sc), "keybindings hotkeys", ModalAction::OpenShortcuts),
        ("icons/download.svg", "Check for Updates", "Action", None, "upgrade version release", ModalAction::CheckForUpdates),
        ("icons/moon.svg", "Switch to Dark Theme", "Theme", None, "appearance dark mode", ModalAction::SetTheme(ThemeMode::Dark)),
        ("icons/sun.svg", "Switch to Light Theme", "Theme", None, "appearance light mode", ModalAction::SetTheme(ThemeMode::Light)),
        ("icons/sun.svg", "Switch to Auto Theme", "Theme", None, "appearance system theme", ModalAction::SetTheme(ThemeMode::Auto)),
        ("icons/arrow-left.svg", "Back to Context Selector", "Action", None, "home clusters contexts", ModalAction::GoHome),
    ];
    for (icon, label, cat, sc, alias, act) in actions_list {
        entries.push((
            PaletteEntry {
                icon,
                label: (*label).into(),
                category: (*cat).into(),
                shortcut: *sc,
                tab_spec: None,
                action: act.clone(),
            },
            (*alias).into(),
        ));
    }

    entries
        .into_iter()
        .filter(|(e, aliases)| {
            q.is_empty()
                || e.label.to_lowercase().contains(&q)
                || e.category.to_lowercase().contains(&q)
                || aliases.contains(&q)
        })
        .map(|(e, _)| e)
        .take(24)
        .collect()
}

pub fn filtered_scoped_items<'a>(state: &'a ModalState, query: &str) -> Vec<&'a ResourceItem> {
    let q = query.trim().to_lowercase();
    state
        .cmd_scope_items
        .iter()
        .filter(|item| {
            q.is_empty()
                || item.name.to_lowercase().contains(&q)
                || item
                    .namespace
                    .as_deref()
                    .map(|ns| ns.to_lowercase().contains(&q))
                    .unwrap_or(false)
                || item.context.to_lowercase().contains(&q)
        })
        .take(30)
        .collect()
}

fn render_command_palette(
    state: &ModalState,
    crds: &[CrdSpec],
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let q = state.cmd_input.read(cx).value().to_string();
    let mut list = div().id("cmd-list").max_h(px(380.0)).overflow_y_scroll().p(px(6.0));

    if let Some(ref scope) = state.cmd_scope {
        let items = filtered_scoped_items(state, &q);
        let sel_idx = if items.is_empty() {
            0
        } else {
            state.cmd_selected_idx.min(items.len() - 1)
        };
        if state.cmd_scope_loading {
            list = list.child(
                div()
                    .px(px(10.0))
                    .py(px(18.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_subtle)
                    .child(format!("Loading {}…", scope.title)),
            );
        } else if items.is_empty() {
            list = list.child(
                div()
                    .px(px(10.0))
                    .py(px(18.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_subtle)
                    .child(format!("No matching {}.", scope.title)),
            );
        } else {
            for (i, item) in items.into_iter().enumerate() {
                let is_sel = i == sel_idx;
                let oa = on_action.clone();
                let act = ModalAction::OpenScopedInstance {
                    context: item.context.clone(),
                    namespace: item.namespace.clone(),
                    name: item.name.clone(),
                    spec: scope.clone(),
                };
                list = list.child(
                    div()
                        .id(("cmd-inst", i))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(6.0))
                        .bg(if is_sel { theme.bg_selected } else { theme.transparent() })
                        .hover(|s| if is_sel { s } else { s.bg(theme.bg_hover) })
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa(act.clone(), window, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .min_w_0()
                                .child(status_dot(item.severity, 6.5, theme))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(if is_sel { theme.text_strong } else { theme.text_default })
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(item.name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .when_some(item.namespace.clone(), |el, ns| {
                                    el.child(div().text_size(px(11.0)).text_color(theme.text_subtle).child(ns))
                                })
                                .child(context_pill(&item.context, None, theme)),
                        ),
                );
            }
        }
    } else {
        let filtered = command_palette_entries(&q, crds);
        let sel_idx = if filtered.is_empty() {
            0
        } else {
            state.cmd_selected_idx.min(filtered.len() - 1)
        };

        if filtered.is_empty() {
            list = list.child(
                div()
                    .px(px(10.0))
                    .py(px(18.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_subtle)
                    .child("No matching commands or resources."),
            );
        } else {
            for (i, entry) in filtered.into_iter().enumerate() {
                let is_sel = i == sel_idx;
                let oa = on_action.clone();
                let act = entry.action.clone();
                let has_tab = entry.tab_spec.is_some();
                list = list.child(
                    div()
                        .id(("cmd-item", i))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(6.0))
                        .bg(if is_sel { theme.bg_selected } else { theme.transparent() })
                        .hover(|s| if is_sel { s } else { s.bg(theme.bg_hover) })
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, window, cx| {
                            oa(act.clone(), window, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .child(icon_svg(entry.icon, 14.0, if is_sel { theme.brand_400 } else { theme.icon_muted }))
                                .child(div().text_size(px(12.5)).text_color(if is_sel { theme.text_strong } else { theme.text_default }).child(entry.label))
                                .child(div().text_size(px(11.0)).text_color(theme.text_placeholder).child(entry.category)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .when(is_sel && has_tab, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(3.0))
                                            .text_size(px(10.5))
                                            .text_color(theme.text_subtle)
                                            .child("Search")
                                            .child(key_hint(&["Tab"], theme)),
                                    )
                                })
                                .when_some(entry.shortcut, |el, sc| {
                                    let keys: Vec<&str> = sc.split(' ').collect();
                                    el.child(key_hint(&keys, theme))
                                }),
                        ),
                );
            }
        }
    }

    let oa_exit = on_action;
    let _ = DetailSubTab::Overview;

    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(14.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .child(icon_svg("icons/search.svg", 16.0, theme.icon_muted))
                .when_some(state.cmd_scope.clone(), |el, sp| {
                    el.child(
                        div()
                            .id("cmd-scope-chip")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(theme.brand_subtle)
                            .border_1()
                            .border_color(theme.brand_800)
                            .text_size(px(11.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.brand_400)
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, w, cx| {
                                oa_exit(ModalAction::ExitPaletteScope, w, cx);
                            }))
                            .child(sp.title)
                            .child(icon_svg("icons/x.svg", 10.0, theme.brand_400)),
                    )
                })
                .child(div().flex_1().child(state.cmd_input.clone()))
                .child(key_hint(&["Esc"], theme)),
        )
        .child(list)
}

fn render_create_resource(
    state: &ModalState,
    target_context: &str,
    selected_template: &str,
    active_contexts: &[String],
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let ctx_name = if target_context.is_empty() {
        active_contexts.first().cloned().unwrap_or_default()
    } else {
        target_context.to_string()
    };
    let oa_close = on_action.clone();
    let oa_apply = on_action.clone();

    let mut tmpl_row = div().flex().flex_wrap().gap(px(5.0));
    for (name, body) in YAML_TEMPLATES {
        let is_sel = *name == selected_template;
        let body_str = (*body).to_string();
        let tmpl_name = *name;
        tmpl_row = tmpl_row.child(
            div()
                .id(gpui::SharedString::from(format!("tmpl-{name}")))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .bg(if is_sel { theme.brand_subtle } else { theme.bg_muted })
                .border_1()
                .border_color(if is_sel { theme.brand_500 } else { theme.border_default })
                .text_color(if is_sel { theme.brand_400 } else { theme.text_muted })
                .text_size(px(11.5))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.modal_state.create_editor.update(cx, |ed, cx| ed.set_value(body_str.clone(), cx));
                    if let Some(ActiveModal::CreateResource { selected_template, .. }) = &mut this.active_modal {
                        *selected_template = tmpl_name;
                    }
                    cx.notify();
                }))
                .child(*name),
        );
    }

    let p_key = crate::theme::PRIMARY_KEY_LABEL;
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .px(px(16.0))
                .pt(px(14.0))
                .pb(px(10.0))
                .child(modal_header("Create Resource", &format!("Target cluster: {ctx_name}"), theme, oa_close.clone(), cx))
                .child(tmpl_row),
        )
        .child(
            div()
                .h(px(380.0))
                .w_full()
                .border_t_1()
                .border_b_1()
                .border_color(theme.border_subtle)
                .bg(theme.bg_card)
                .child(state.create_editor.clone()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(16.0))
                .py(px(12.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_subtle)
                        .child("Multiple YAML documents can be separated with ---"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .when(!ctx_name.is_empty(), |el| el.child(context_pill(&ctx_name, None, theme)))
                        .child(
                            btn_outline("cr-cancel", "Cancel", theme)
                                .h(px(28.0))
                                .px(px(10.0))
                                .text_size(px(12.5))
                                .on_click(cx.listener(move |_, _, w, cx| oa_close(ModalAction::Close, w, cx))),
                        )
                        .child(
                            btn_primary("cr-apply", "", theme)
                                .h(px(28.0))
                                .px(px(12.0))
                                .gap(px(6.0))
                                .text_size(px(12.5))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    let yaml = this.modal_state.create_editor.read(cx).value();
                                    oa_apply(ModalAction::ApplyCreateYaml { context: ctx_name.clone(), yaml }, w, cx);
                                }))
                                .child("Apply")
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.text_on_color.opacity(0.75))
                                        .child(format!("{p_key}↵")),
                                ),
                        ),
                ),
        )
}

fn render_port_forwards(
    state: &ModalState,
    port_forwards: &[PortForwardEntry],
    prefill_ctx: &str,
    prefill_ns: &str,
    prefill_kind: &str,
    prefill_name: &str,
    _prefill_port: &str,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_close = on_action.clone();
    let oa_start = on_action.clone();
    let pctx = prefill_ctx.to_string();
    let pns = prefill_ns.to_string();
    let pkind = prefill_kind.to_string();
    let pname = prefill_name.to_string();

    let mut list = div().w_full().flex().flex_col().gap(px(6.0));
    if port_forwards.is_empty() {
        list = list.child(div().py(px(18.0)).text_size(px(12.0)).text_color(theme.text_subtle).child("No active port forwards."));
    } else {
        for (i, pf) in port_forwards.iter().enumerate() {
            let url = format!("http://127.0.0.1:{}", pf.local_port);
            let url_open = url.clone();
            let url_copy = url.clone();
            let id_stop = pf.id.clone();
            let oa_stop = on_action.clone();
            list = list.child(
                div()
                    .id(("pf-row", i))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(7.0))
                    .bg(theme.bg_default)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .child(
                        div().flex().items_center().gap(px(8.0))
                            .child(status_dot(crate::k8s::resources::StatusSeverity::Healthy, 7.0, theme))
                            .child(div().font_family(crate::theme::MONO_FONT).text_size(px(12.0)).text_color(theme.text_strong).child(format!("localhost:{} → :{}", pf.local_port, pf.target_port)))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child(format!("{} / {}/{}", pf.context, pf.namespace, pf.name))),
                    )
                    .child(
                        div().flex().items_center().gap(px(4.0))
                            .child(
                                btn_ghost(gpui::SharedString::from(format!("pf-open-{i}")), theme)
                                    .on_click(move |_, _, _| { let _ = open::that(&url_open); })
                                    .child(icon_svg("icons/external-link.svg", 13.0, theme.icon_muted)),
                            )
                            .child(
                                btn_ghost(gpui::SharedString::from(format!("pf-copy-{i}")), theme)
                                    .on_click(move |_, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(url_copy.clone())); })
                                    .child(icon_svg("icons/copy.svg", 13.0, theme.icon_muted)),
                            )
                            .child(
                                btn_danger(gpui::SharedString::from(format!("pf-stop-{i}")), "Stop", theme)
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .text_size(px(12.0))
                                    .on_click(cx.listener(move |_, _, w, cx| oa_stop(ModalAction::StopPortForward(id_stop.clone()), w, cx))),
                            ),
                    ),
            );
        }
    }

    let show_form = !prefill_name.is_empty();

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .p(px(16.0))
        .child(modal_header("Port Forwards", "Local tunnels into cluster pods and services", theme, oa_close, cx))
        .when(show_form, |el| {
            el.child(
                div()
                    .p(px(12.0))
                    .rounded(px(7.0))
                    .bg(theme.bg_default)
                    .border_1()
                    .border_color(theme.border_default)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().text_size(px(12.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(format!("New forward: {prefill_kind}/{prefill_name} ({prefill_ns})")))
                    .child(
                        div().flex().items_center().gap(px(8.0))
                            .child(div().flex_1().px(px(8.0)).h(px(28.0)).flex().items_center().rounded(px(5.0)).bg(theme.bg_card).border_1().border_color(theme.border_default).child(state.pf_local_input.clone()))
                            .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child("→"))
                            .child(div().w(px(90.0)).px(px(8.0)).h(px(28.0)).flex().items_center().rounded(px(5.0)).bg(theme.bg_card).border_1().border_color(theme.border_default).child(state.pf_target_input.clone()))
                            .child(
                                btn_primary("pf-start", "Start", theme).h(px(28.0)).on_click(cx.listener(move |this, _, w, cx| {
                                    let lp: u16 = this.modal_state.pf_local_input.read(cx).value().trim().parse().unwrap_or(0);
                                    let tp: u16 = this.modal_state.pf_target_input.read(cx).value().trim().parse().unwrap_or(80);
                                    oa_start(
                                        ModalAction::StartPortForward {
                                            context: pctx.clone(),
                                            namespace: pns.clone(),
                                            kind: pkind.clone(),
                                            name: pname.clone(),
                                            local_port: lp,
                                            target_port: tp,
                                        },
                                        w,
                                        cx,
                                    );
                                })),
                            ),
                    ),
            )
        })
        .child(
            div()
                .id("pf-list")
                .max_h(px(280.0))
                .overflow_y_scroll()
                .child(list),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_scale_modal(
    state: &ModalState,
    prefs: &Preferences,
    context: &str,
    namespace: &str,
    spec: &ResourceSpec,
    name: &str,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_close = on_action.clone();
    let oa_ok = on_action.clone();
    let oa_unlock = on_action;
    let (c, ns, sp, nm) = (context.to_string(), namespace.to_string(), spec.clone(), name.to_string());
    let val = state.scale_value;
    let locked = prefs.is_context_locked(context);
    let c_unlock = context.to_string();

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .p(px(18.0))
        .child(modal_header(&format!("Scale {}", spec.kind), &format!("{context} · {namespace}/{name}"), theme, oa_close.clone(), cx))
        .when(locked, |el| {
            el.child(
                div()
                    .p(px(12.0))
                    .rounded(px(7.0))
                    .bg(theme.warning_bg_subtle)
                    .border_1()
                    .border_color(theme.warning_border_subtle)
                    .text_size(px(12.0))
                    .text_color(theme.warning_text)
                    .child(format!("Protected context ({context}) is locked. Unlock before scaling resources.")),
            )
        })
        .when(!locked, |el| {
            el.child(
                div().flex().items_center().justify_center().gap(px(16.0)).py(px(10.0))
                    .child(btn_outline("sc-minus", "−", theme).w(px(36.0)).h(px(36.0)).on_click(cx.listener(|this, _, _, cx| {
                        this.modal_state.scale_value = (this.modal_state.scale_value - 1).max(0);
                        cx.notify();
                    })))
                    .child(div().text_size(px(28.0)).font_weight(gpui::FontWeight::BOLD).text_color(theme.text_strong).w(px(64.0)).text_center().child(val.to_string()))
                    .child(btn_outline("sc-plus", "+", theme).w(px(36.0)).h(px(36.0)).on_click(cx.listener(|this, _, _, cx| {
                        this.modal_state.scale_value += 1;
                        cx.notify();
                    }))),
            )
        })
        .child(
            div().flex().justify_end().gap(px(8.0))
                .child(btn_ghost("sc-cancel", theme).on_click(cx.listener(move |_, _, w, cx| oa_close(ModalAction::Close, w, cx))).child("Cancel"))
                .when(locked, |el| {
                    el.child(btn_outline("sc-unlock", "Unlock Context", theme).on_click(cx.listener(move |_, _, w, cx| {
                        oa_unlock(ModalAction::UnlockContexts(vec![c_unlock.clone()]), w, cx);
                    })))
                })
                .when(!locked, |el| {
                    el.child(btn_primary("sc-ok", "Confirm", theme).on_click(cx.listener(move |this, _, w, cx| {
                        oa_ok(ModalAction::ConfirmScale { context: c.clone(), namespace: ns.clone(), spec: sp.clone(), name: nm.clone(), replicas: this.modal_state.scale_value }, w, cx);
                    })))
                }),
        )
}

fn render_action_confirm(
    action: &PendingConfirmAction,
    prefs: &Preferences,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_close = on_action.clone();
    let oa_ok = on_action.clone();
    let oa_unlock = on_action;
    let action_owned = action.clone();

    let (context, title, subtitle, description, confirm_label, is_danger) = match action {
        PendingConfirmAction::Restart { context, namespace, spec, name } => (
            context.clone(),
            format!("Restart {}?", spec.kind),
            format!("{context} · {namespace}/{name}"),
            "Existing pods will be replaced by new pods with the same spec.".to_string(),
            "Restart".to_string(),
            false,
        ),
        PendingConfirmAction::ToggleCordon { context, name, unschedulable } => (
            context.clone(),
            if *unschedulable { "Cordon Node?".to_string() } else { "Uncordon Node?".to_string() },
            format!("{context} · {name}"),
            if *unschedulable {
                "Mark this node as unschedulable so Kubernetes will not schedule new pods onto it.".to_string()
            } else {
                "Mark this node as schedulable so Kubernetes can place new pods onto it again.".to_string()
            },
            if *unschedulable { "Cordon".to_string() } else { "Uncordon".to_string() },
            *unschedulable,
        ),
        PendingConfirmAction::TriggerCronJob { context, namespace, name } => (
            context.clone(),
            "Trigger CronJob?".to_string(),
            format!("{context} · {namespace}/{name}"),
            "A new manual Job will be created immediately from this CronJob's jobTemplate.".to_string(),
            "Create Job".to_string(),
            false,
        ),
        PendingConfirmAction::ToggleCronJobSuspend { context, namespace, name, suspend } => (
            context.clone(),
            if *suspend { "Suspend CronJob?".to_string() } else { "Resume CronJob?".to_string() },
            format!("{context} · {namespace}/{name}"),
            if *suspend {
                "Subsequent scheduled executions will be paused until resumed. Currently running jobs are unaffected.".to_string()
            } else {
                "Scheduled executions will resume according to this CronJob's schedule.".to_string()
            },
            if *suspend { "Suspend".to_string() } else { "Resume".to_string() },
            *suspend,
        ),
        PendingConfirmAction::DrainNode { context, name } => (
            context.clone(),
            "Drain Node?".to_string(),
            format!("{context} · {name}"),
            "This will cordon the node and evict all non-DaemonSet pods scheduled on it.".to_string(),
            "Drain Node".to_string(),
            true,
        ),
        PendingConfirmAction::HelmRollback { context, namespace, name, revision } => (
            context.clone(),
            "Rollback Helm Release?".to_string(),
            format!("{context} · {namespace}/{name}"),
            match revision {
                Some(r) => format!("Roll back release `{name}` to revision {r} via Helm."),
                None => format!("Roll back release `{name}` to the previous revision via Helm."),
            },
            "Rollback".to_string(),
            false,
        ),
        PendingConfirmAction::HelmUninstall { context, namespace, name } => (
            context.clone(),
            "Uninstall Helm Release?".to_string(),
            format!("{context} · {namespace}/{name}"),
            format!("This will permanently uninstall Helm release `{name}` and delete all resources managed by it."),
            "Uninstall".to_string(),
            true,
        ),
        PendingConfirmAction::Reconcile { context, namespace, spec, name } => {
            let verb = spec.supports_reconcile().unwrap_or("Sync");
            let obj = match namespace {
                Some(ns) => format!("{context} · {ns}/{name}"),
                None => format!("{context} · {name}"),
            };
            (
                context.clone(),
                format!("{verb} {}?", spec.kind),
                obj,
                "Trigger an immediate sync / reconciliation for this resource.".to_string(),
                verb.to_string(),
                false,
            )
        }
    };

    let locked = prefs.is_context_locked(&context);
    let ctx_unlock = context.clone();

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .p(px(18.0))
        .child(modal_header(&title, &subtitle, theme, oa_close.clone(), cx))
        .when(locked, |el| {
            el.child(
                div()
                    .p(px(12.0))
                    .rounded(px(7.0))
                    .bg(theme.warning_bg_subtle)
                    .border_1()
                    .border_color(theme.warning_border_subtle)
                    .text_size(px(12.0))
                    .text_color(theme.warning_text)
                    .child(format!(
                        "Protected context ({context}) is locked. Unlock before performing this action."
                    )),
            )
        })
        .when(!locked, |el| {
            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_size(px(12.5)).text_color(theme.text_muted).child(description))
                    .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child("Do you want to continue?")),
            )
        })
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.0))
                .child(
                    btn_ghost("act-cancel", theme)
                        .on_click(cx.listener(move |_, _, w, cx| oa_close(ModalAction::Close, w, cx)))
                        .child("Cancel"),
                )
                .when(locked, |el| {
                    el.child(btn_outline("act-unlock", "Unlock Context", theme).on_click(cx.listener(move |_, _, w, cx| {
                        oa_unlock(ModalAction::UnlockContexts(vec![ctx_unlock.clone()]), w, cx);
                    })))
                })
                .when(!locked, |el| {
                    if is_danger {
                        el.child(btn_danger("act-confirm", confirm_label.clone(), theme).on_click(cx.listener(move |_, _, w, cx| {
                            oa_ok(ModalAction::ConfirmAction(action_owned.clone()), w, cx);
                        })))
                    } else {
                        el.child(btn_primary("act-confirm", confirm_label.clone(), theme).on_click(cx.listener(move |_, _, w, cx| {
                            oa_ok(ModalAction::ConfirmAction(action_owned.clone()), w, cx);
                        })))
                    }
                }),
        )
}

fn render_delete_confirm(
    targets: &[DeleteTarget],
    prefs: &Preferences,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_close = on_action.clone();
    let oa_del = on_action.clone();
    let oa_unlock = on_action.clone();
    let mut locked_ctxs: Vec<String> = targets
        .iter()
        .map(|t| t.context.clone())
        .filter(|c| prefs.is_context_locked(c))
        .collect();
    locked_ctxs.sort();
    locked_ctxs.dedup();
    let locked = !locked_ctxs.is_empty();
    let targets_owned = targets.to_vec();

    let (title, subtitle) = if targets.len() == 1 {
        let t = &targets[0];
        let sub = format!(
            "{} · {}",
            t.context,
            t.namespace
                .as_deref()
                .map(|n| format!("{n}/{}", t.name))
                .unwrap_or_else(|| t.name.clone())
        );
        (format!("Delete {}?", t.spec.kind), sub)
    } else {
        let kind = targets.first().map(|t| t.spec.plural.as_str()).unwrap_or("resources");
        (
            format!("Delete {} {kind}?", targets.len()),
            targets.iter().take(3).map(|t| t.name.as_str()).collect::<Vec<_>>().join(", "),
        )
    };

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .p(px(18.0))
        .child(modal_header(&title, &subtitle, theme, oa_close.clone(), cx))
        .when(locked, |el| {
            el.child(
                div()
                    .p(px(12.0))
                    .rounded(px(7.0))
                    .bg(theme.warning_bg_subtle)
                    .border_1()
                    .border_color(theme.warning_border_subtle)
                    .text_size(px(12.0))
                    .text_color(theme.warning_text)
                    .child(format!(
                        "Protected context ({}) is locked. Unlock before deleting resources.",
                        locked_ctxs.join(", ")
                    )),
            )
        })
        .when(!locked, |el| {
            el.child(div().text_size(px(12.5)).text_color(theme.text_muted).child("This action cannot be undone. Selected resources will be deleted from the cluster immediately."))
        })
        .child(
            div().flex().justify_end().gap(px(8.0))
                .child(btn_ghost("del-cancel", theme).on_click(cx.listener(move |_, _, w, cx| oa_close(ModalAction::Close, w, cx))).child("Cancel"))
                .when(locked, |el| {
                    el.child(btn_outline("del-unlock", "Unlock Context", theme).on_click(cx.listener(move |_, _, w, cx| {
                        oa_unlock(ModalAction::UnlockContexts(locked_ctxs.clone()), w, cx);
                    })))
                })
                .when(!locked, |el| {
                    let del_btn = if targets_owned.len() > 1 {
                        format!("Delete {} Resources", targets_owned.len())
                    } else {
                        "Delete Resource".to_string()
                    };
                    el.child(btn_danger("del-confirm", del_btn, theme).on_click(cx.listener(move |_, _, w, cx| {
                        oa_del(ModalAction::ConfirmDelete(targets_owned.clone()), w, cx);
                    })))
                }),
        )
}

fn render_workspace_editor(
    state: &ModalState,
    existing_id: Option<String>,
    contexts: &[String],
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_close = on_action.clone();
    let oa_save = on_action.clone();
    let ctxs = contexts.to_vec();

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .p(px(18.0))
        .child(modal_header(if existing_id.is_some() { "Edit Workspace" } else { "New Workspace" }, "Group multiple clusters to open together", theme, oa_close.clone(), cx))
        .child(
            div()
                .flex()
                .items_center()
                .h(px(34.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .bg(theme.bg_default)
                .border_1()
                .border_color(theme.border_default)
                .child(state.ws_name_input.clone()),
        )
        .child(div().flex().flex_wrap().gap(px(5.0)).children(contexts.iter().map(|c| chip(c.clone(), theme))))
        .child(
            div().flex().justify_end().gap(px(8.0))
                .child(btn_ghost("ws-cancel", theme).on_click(cx.listener(move |_, _, w, cx| oa_close(ModalAction::Close, w, cx))).child("Cancel"))
                .child(btn_primary("ws-save", "Save Workspace", theme).on_click(cx.listener(move |this, _, w, cx| {
                    let name = this.modal_state.ws_name_input.read(cx).value().trim().to_string();
                    if !name.is_empty() {
                        oa_save(ModalAction::SaveWorkspace { id: existing_id.clone(), name, contexts: ctxs.clone() }, w, cx);
                    }
                }))),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_settings(
    active_tab: SettingsTab,
    state: &ModalState,
    prefs: &Preferences,
    all_contexts: &[KubeContextInfo],
    update_state: &UpdateState,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_close = on_action.clone();
    let has_update = matches!(update_state, UpdateState::Available(_));

    let nav_items: &[(SettingsTab, &'static str, &'static str)] = &[
        (SettingsTab::General, "General", "icons/settings.svg"),
        (SettingsTab::Kubeconfig, "Kubeconfig", "icons/folder.svg"),
        (SettingsTab::Contexts, "Contexts", "icons/kubernetes.svg"),
        (SettingsTab::Workspaces, "Workspaces", "icons/layers.svg"),
        (SettingsTab::LogViewer, "Log Viewer", "icons/file-text.svg"),
        (SettingsTab::Terminal, "Terminal", "icons/terminal.svg"),
        (SettingsTab::Shortcuts, "Shortcuts", "icons/keyboard.svg"),
        (SettingsTab::Update, "Update", "icons/download.svg"),
    ];

    let mut left_nav = div()
        .w(px(186.0))
        .flex_shrink_0()
        .h_full()
        .bg(theme.bg_subtle)
        .border_r_1()
        .border_color(theme.border_subtle)
        .p(px(10.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .px(px(8.0))
                .pt(px(4.0))
                .pb(px(10.0))
                .text_size(px(14.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_strong)
                .child("Settings"),
        );

    for (tab, label, icon) in nav_items {
        let is_sel = *tab == active_tab;
        let t_val = *tab;
        let oa_tab = on_action.clone();
        left_nav = left_nav.child(
            div()
                .id(gpui::SharedString::from(format!("set-nav-{label}")))
                .flex()
                .items_center()
                .justify_between()
                .px(px(9.0))
                .py(px(7.0))
                .rounded(px(6.0))
                .bg(if is_sel { theme.bg_muted } else { theme.transparent() })
                .hover(|s| if is_sel { s } else { s.bg(theme.bg_hover) })
                .cursor_pointer()
                .on_click(cx.listener(move |_, _, w, cx| {
                    oa_tab(ModalAction::SelectSettingsTab(t_val), w, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(icon_svg(*icon, 14.0, if is_sel { theme.brand_400 } else { theme.icon_muted }))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(if is_sel { gpui::FontWeight::MEDIUM } else { gpui::FontWeight::NORMAL })
                                .text_color(if is_sel { theme.text_strong } else { theme.text_muted })
                                .child(*label),
                        ),
                )
                .when(*tab == SettingsTab::Update && has_update, |el| {
                    el.child(div().size(px(7.0)).rounded_full().bg(theme.brand_500))
                }),
        );
    }

    let content: gpui::AnyElement = match active_tab {
        SettingsTab::General => render_settings_general(prefs, theme, on_action.clone(), cx).into_any_element(),
        SettingsTab::Kubeconfig => render_settings_kubeconfig(state, prefs, theme, on_action.clone(), cx).into_any_element(),
        SettingsTab::Contexts => render_settings_contexts(state, prefs, all_contexts, theme, on_action.clone(), cx).into_any_element(),
        SettingsTab::Workspaces => render_settings_workspaces(prefs, theme, on_action.clone(), cx).into_any_element(),
        SettingsTab::LogViewer => render_settings_log_viewer(state, prefs, theme, on_action.clone(), cx).into_any_element(),
        SettingsTab::Terminal => render_settings_terminal(state, prefs, theme, on_action.clone(), cx).into_any_element(),
        SettingsTab::Shortcuts => render_settings_shortcuts_pane(theme).into_any_element(),
        SettingsTab::Update => render_settings_update_pane(prefs, update_state, theme, on_action.clone(), cx).into_any_element(),
    };

    div()
        .flex()
        .h(px(560.0))
        .w_full()
        .child(left_nav)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .px(px(14.0))
                        .pt(px(10.0))
                        .child(
                            btn_ghost("settings-x", theme)
                                .px(px(4.0))
                                .on_click(cx.listener(move |_, _, w, cx| oa_close(ModalAction::Close, w, cx)))
                                .child(icon_svg("icons/x.svg", 15.0, theme.icon_muted)),
                        ),
                )
                .child(
                    div()
                        .id("settings-right-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(22.0))
                        .pb(px(22.0))
                        .child(content),
                ),
        )
}

fn render_settings_general(
    prefs: &Preferences,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_iv1 = on_action.clone();
    let oa_iv2 = on_action.clone();
    let oa_iv3 = on_action.clone();
    let oa_sb1 = on_action.clone();
    let oa_sb2 = on_action.clone();

    let theme_cards = [
        (ThemeMode::Auto, "Auto", gpui::rgb(0x27272a), gpui::rgb(0xf4f4f5)),
        (ThemeMode::Light, "Light", gpui::rgb(0xffffff), gpui::rgb(0xe4e4e7)),
        (ThemeMode::Dark, "Dark", gpui::rgb(0x18181b), gpui::rgb(0x27272a)),
    ];

    div()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(
            div().flex().flex_col().gap(px(4.0))
                .child(div().text_size(px(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("General"))
                .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child("Appearance, startup behavior, and default landing view.")),
        )
        .child(
            div().flex().flex_col().gap(px(8.0))
                .child(div().text_size(px(12.5)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child("Theme"))
                .child(
                    div().flex().gap(px(10.0)).children(theme_cards.into_iter().map(|(mode, label, bg_a, bg_b)| {
                        let active = prefs.theme == mode;
                        let oa_t = on_action.clone();
                        div()
                            .id(gpui::SharedString::from(format!("st-theme-card-{label}")))
                            .flex_1()
                            .p(px(10.0))
                            .rounded(px(10.0))
                            .bg(if active { theme.bg_selected } else { theme.bg_default })
                            .border_1()
                            .border_color(if active { theme.brand_500 } else { theme.border_default })
                            .hover(|s| s.border_color(if active { theme.brand_500 } else { theme.border_strong }))
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .on_click(cx.listener(move |_, _, w, cx| oa_t(ModalAction::SetTheme(mode), w, cx)))
                            .child(
                                div()
                                    .h(px(46.0))
                                    .w_full()
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(theme.border_subtle)
                                    .overflow_hidden()
                                    .flex()
                                    .child(div().flex_1().h_full().bg(bg_a))
                                    .child(div().flex_1().h_full().bg(bg_b)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(div().text_size(px(12.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(if active { theme.text_strong } else { theme.text_muted }).child(label))
                                    .when(active, |el| el.child(icon_svg("icons/check.svg", 12.0, theme.brand_400))),
                            )
                    })),
                ),
        )
        .child(div().h(px(1.0)).bg(theme.border_subtle))
        .child(setting_row(
            "Initial View",
            div().flex().gap(px(6.0))
                .child(seg_btn("iv-health", "Health", prefs.initial_view == InitialView::Health, theme).on_click(cx.listener(move |_, _, w, cx| oa_iv1(ModalAction::SetInitialView(InitialView::Health), w, cx))))
                .child(seg_btn("iv-dep", "Deployments", prefs.initial_view == InitialView::Deployments, theme).on_click(cx.listener(move |_, _, w, cx| oa_iv2(ModalAction::SetInitialView(InitialView::Deployments), w, cx))))
                .child(seg_btn("iv-pod", "Pods", prefs.initial_view == InitialView::Pods, theme).on_click(cx.listener(move |_, _, w, cx| oa_iv3(ModalAction::SetInitialView(InitialView::Pods), w, cx)))),
            theme,
        ))
        .child(setting_row(
            "Startup Behaviour",
            div().flex().gap(px(6.0))
                .child(seg_btn("sb-sel", "Context Selector", prefs.startup_behaviour == StartupBehaviour::ContextSelector, theme).on_click(cx.listener(move |_, _, w, cx| oa_sb1(ModalAction::SetStartupBehaviour(StartupBehaviour::ContextSelector), w, cx))))
                .child(seg_btn("sb-prev", "Previous Context", prefs.startup_behaviour == StartupBehaviour::PreviousContext, theme).on_click(cx.listener(move |_, _, w, cx| oa_sb2(ModalAction::SetStartupBehaviour(StartupBehaviour::PreviousContext), w, cx)))),
            theme,
        ))
        .child(div().h(px(1.0)).bg(theme.border_subtle))
        .child(setting_row(
            "Metrics Refresh Interval",
            div().flex().gap(px(5.0)).children(MetricsRefreshInterval::ALL.iter().copied().map(|iv| {
                let oa_mi = on_action.clone();
                let label = iv.label();
                seg_btn(
                    gpui::SharedString::from(format!("mi-{label}")),
                    label,
                    prefs.metrics_refresh_interval == iv,
                    theme,
                )
                .on_click(cx.listener(move |_, _, w, cx| {
                    oa_mi(ModalAction::SetMetricsRefreshInterval(iv), w, cx);
                }))
            })),
            theme,
        ))
}

fn render_settings_kubeconfig(
    state: &ModalState,
    prefs: &Preferences,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let discovered = discover_kubeconfig_paths(prefs.kubeconfigs.as_deref());
    let custom_paths = prefs.kubeconfigs.clone().unwrap_or_default();
    let is_custom = prefs.kubeconfigs.is_some();
    let oa_add = on_action.clone();
    let oa_reset = on_action.clone();
    let reveal_label = if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in Folder" };

    let mut list = div().flex().flex_col().gap(px(6.0));
    for (i, pb) in discovered.iter().enumerate() {
        let p_str = pb.display().to_string();
        let pb_reveal = pb.clone();
        let p_rm = p_str.clone();
        let oa_rev = on_action.clone();
        let oa_rm = on_action.clone();
        let can_rm = is_custom && custom_paths.iter().any(|x| x == &p_str);
        list = list.child(
            div()
                .id(("kc-file", i))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(7.0))
                .bg(theme.bg_default)
                .border_1()
                .border_color(theme.border_default)
                .child(
                    div().flex().items_center().gap(px(8.0)).min_w_0().flex_1()
                        .child(icon_svg("icons/file-text.svg", 14.0, theme.icon_muted))
                        .child(div().font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_default).overflow_hidden().text_ellipsis().child(p_str)),
                )
                .child(
                    div().flex().items_center().gap(px(6.0)).flex_shrink_0()
                        .child(btn_outline(gpui::SharedString::from(format!("kc-rev-{i}")), reveal_label, theme).h(px(26.0)).px(px(8.0)).text_size(px(12.0)).on_click(cx.listener(move |_, _, w, cx| {
                            oa_rev(ModalAction::RevealPath(pb_reveal.clone()), w, cx);
                        })))
                        .when(can_rm, |el| {
                            el.child(btn_ghost(gpui::SharedString::from(format!("kc-rm-{i}")), theme).on_click(cx.listener(move |_, _, w, cx| {
                                oa_rm(ModalAction::RemoveKubeconfigPath(p_rm.clone()), w, cx);
                            })).child(icon_svg("icons/trash.svg", 12.5, theme.danger_icon)))
                        }),
                ),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div().flex().flex_col().gap(px(4.0))
                .child(div().text_size(px(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Kubeconfig"))
                .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child(if is_custom {
                    "Using custom kubeconfig file list."
                } else {
                    "Auto-discovered from KUBECONFIG or ~/.kube/config."
                })),
        )
        .child(list)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .h(px(32.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .bg(theme.bg_default)
                        .border_1()
                        .border_color(theme.border_default)
                        .flex()
                        .items_center()
                        .child(state.kubeconfig_path_input.clone()),
                )
                .child(btn_primary("kc-add-btn", "Add File", theme).h(px(32.0)).on_click(cx.listener(move |this, _, w, cx| {
                    let val = this.modal_state.kubeconfig_path_input.read(cx).value().trim().to_string();
                    if !val.is_empty() {
                        oa_add(ModalAction::AddKubeconfigPath(val), w, cx);
                    }
                })))
                .when(is_custom, |el| {
                    el.child(btn_outline("kc-reset-btn", "Use Default", theme).h(px(32.0)).on_click(cx.listener(move |_, _, w, cx| {
                        oa_reset(ModalAction::ResetKubeconfigPaths, w, cx);
                    })))
                }),
        )
}

fn render_settings_contexts(
    state: &ModalState,
    prefs: &Preferences,
    all_contexts: &[KubeContextInfo],
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let selected_ctx = state
        .editing_context
        .clone()
        .or_else(|| all_contexts.first().map(|c| c.name.clone()));

    let mut ctx_list = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.0));

    for (i, c) in all_contexts.iter().enumerate() {
        let is_sel = selected_ctx.as_deref() == Some(c.name.as_str());
        let cn = c.name.clone();
        let oa_sel = on_action.clone();
        let alias = prefs.contexts.get(&c.name).and_then(|p| p.alias.as_deref());
        let is_locked = prefs.is_context_locked(&c.name);
        ctx_list = ctx_list.child(
            div()
                .id(("set-ctx-row", i))
                .flex()
                .items_center()
                .gap(px(7.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(if is_sel { theme.bg_selected } else { theme.transparent() })
                .hover(|s| if is_sel { s } else { s.bg(theme.bg_hover) })
                .cursor_pointer()
                .on_click(cx.listener(move |_, _, w, cx| {
                    oa_sel(ModalAction::SelectEditingContext(cn.clone()), w, cx);
                }))
                .child(icon_svg(c.provider.icon_path(), 13.0, theme.provider_color(c.provider)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.0))
                        .text_color(if is_sel { theme.text_strong } else { theme.text_default })
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(c.display_title(alias)),
                )
                .when(is_locked, |el| el.child(icon_svg("icons/lock.svg", 11.0, theme.warning_icon))),
        );
    }

    let editor = if let Some(ctx_name) = selected_ctx {
        let c_pref = prefs.contexts.get(&ctx_name);
        let cur_color = c_pref.and_then(|p| p.color);
        let is_locked = c_pref.map(|p| p.locked).unwrap_or(false);
        let cn_save = ctx_name.clone();
        let cn_lock = ctx_name.clone();
        let oa_save = on_action.clone();
        let oa_lock = on_action.clone();

        let mut swatches = div().flex().items_center().gap(px(6.0));
        let cn_none = ctx_name.clone();
        let oa_none = on_action.clone();
        swatches = swatches.child(
            div()
                .id("ctx-col-auto")
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .border_1()
                .border_color(if cur_color.is_none() { theme.brand_500 } else { theme.border_default })
                .bg(if cur_color.is_none() { theme.brand_subtle } else { theme.bg_default })
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .cursor_pointer()
                .on_click(cx.listener(move |_, _, w, cx| {
                    oa_none(ModalAction::SetContextColor { context: cn_none.clone(), color: None }, w, cx);
                }))
                .child("Auto"),
        );
        for idx in 0..8usize {
            let (bg, border, dot) = theme.cluster_color(idx);
            let is_cur = cur_color == Some(idx);
            let cn_c = ctx_name.clone();
            let oa_c = on_action.clone();
            swatches = swatches.child(
                div()
                    .id(("ctx-col", idx))
                    .size(px(22.0))
                    .rounded_full()
                    .bg(bg)
                    .border_2()
                    .border_color(if is_cur { dot } else { border })
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, w, cx| {
                        oa_c(ModalAction::SetContextColor { context: cn_c.clone(), color: Some(idx) }, w, cx);
                    }))
                    .child(div().size(px(8.0)).rounded_full().bg(dot)),
            );
        }

        div()
            .flex_1()
            .min_w_0()
            .pl(px(14.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div().flex().flex_col().gap(px(2.0))
                    .child(div().text_size(px(13.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(ctx_name))
                    .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Customize alias, tags, badge color, and delete protection.")),
            )
            .child(
                div().flex().flex_col().gap(px(5.0))
                    .child(div().text_size(px(12.0)).text_color(theme.text_muted).child("Alias"))
                    .child(
                        div().h(px(32.0)).px(px(10.0)).rounded(px(6.0)).bg(theme.bg_default).border_1().border_color(theme.border_default).flex().items_center()
                            .child(state.ctx_alias_input.clone()),
                    ),
            )
            .child(
                div().flex().flex_col().gap(px(5.0))
                    .child(div().text_size(px(12.0)).text_color(theme.text_muted).child("Tags (comma separated)"))
                    .child(
                        div().h(px(32.0)).px(px(10.0)).rounded(px(6.0)).bg(theme.bg_default).border_1().border_color(theme.border_default).flex().items_center()
                            .child(state.ctx_tags_input.clone()),
                    ),
            )
            .child(
                div().flex().flex_col().gap(px(6.0))
                    .child(div().text_size(px(12.0)).text_color(theme.text_muted).child("Badge Color"))
                    .child(swatches),
            )
            .child(setting_row(
                "Protect Context (Read-Only Guard)",
                btn_outline(
                    "ctx-lock-toggle",
                    if is_locked { "Locked" } else { "Unlocked" },
                    theme,
                )
                .h(px(26.0))
                .on_click(cx.listener(move |_, _, w, cx| {
                    oa_lock(ModalAction::ToggleContextLock(cn_lock.clone()), w, cx);
                })),
                theme,
            ))
            .child(
                div().flex().justify_end().pt(px(4.0))
                    .child(btn_primary("ctx-meta-save", "Save Changes", theme).on_click(cx.listener(move |this, _, w, cx| {
                        let alias = this.modal_state.ctx_alias_input.read(cx).value().trim().to_string();
                        let tags_csv = this.modal_state.ctx_tags_input.read(cx).value().trim().to_string();
                        oa_save(ModalAction::SaveContextMeta { context: cn_save.clone(), alias, tags_csv }, w, cx);
                    }))),
            )
            .into_any_element()
    } else {
        div()
            .flex_1()
            .pl(px(14.0))
            .text_size(px(12.0))
            .text_color(theme.text_subtle)
            .child("No kubeconfig contexts found.")
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div().flex().flex_col().gap(px(4.0))
                .child(div().text_size(px(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Contexts"))
                .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child("Organize clusters with aliases, tags, colors, and delete locks.")),
        )
        .child(
            div()
                .flex()
                .items_start()
                .child(
                    div()
                        .id("set-ctx-list")
                        .w(px(210.0))
                        .flex_shrink_0()
                        .max_h(px(420.0))
                        .overflow_y_scroll()
                        .pr(px(8.0))
                        .border_r_1()
                        .border_color(theme.border_subtle)
                        .child(ctx_list),
                )
                .child(editor),
        )
}

fn render_settings_workspaces(
    prefs: &Preferences,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let mut list = div().flex().flex_col().gap(px(8.0));
    if prefs.workspaces.is_empty() {
        list = list.child(div().py(px(18.0)).text_size(px(12.0)).text_color(theme.text_subtle).child("No workspaces saved yet. Select multiple contexts on Home or in the Context Switcher to save a workspace."));
    } else {
        for (i, ws) in prefs.workspaces.iter().enumerate() {
            let ws_edit = ws.clone();
            let ws_del = ws.id.clone();
            let oa_ed = on_action.clone();
            let oa_dl = on_action.clone();
            list = list.child(
                div()
                    .id(("set-ws", i))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .p(px(12.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_default)
                    .border_1()
                    .border_color(theme.border_default)
                    .child(
                        div().flex().flex_col().gap(px(3.0)).min_w_0().flex_1()
                            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_strong).child(ws.name.clone()))
                            .child(div().text_size(px(11.5)).text_color(theme.text_subtle).overflow_hidden().text_ellipsis().child(ws.contexts.join(", "))),
                    )
                    .child(
                        div().flex().items_center().gap(px(6.0))
                            .child(btn_outline(gpui::SharedString::from(format!("set-ws-ed-{i}")), "Edit", theme).h(px(26.0)).px(px(8.0)).text_size(px(12.0)).on_click(cx.listener(move |_, _, w, cx| {
                                oa_ed(ModalAction::EditWorkspaceFromSettings(ws_edit.clone()), w, cx);
                            })))
                            .child(btn_ghost(gpui::SharedString::from(format!("set-ws-del-{i}")), theme).on_click(cx.listener(move |_, _, w, cx| {
                                oa_dl(ModalAction::DeleteWorkspaceFromSettings(ws_del.clone()), w, cx);
                            })).child(icon_svg("icons/trash.svg", 13.0, theme.danger_icon))),
                    ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div().flex().flex_col().gap(px(4.0))
                .child(div().text_size(px(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Workspaces"))
                .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child("Saved groups of clusters you frequently inspect together.")),
        )
        .child(list)
}

fn render_settings_log_viewer(
    state: &ModalState,
    prefs: &Preferences,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let font_sizes: &[f32] = &[11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 18.0];
    let font_families: &[&str] = &["JetBrains Mono", "Menlo", "SF Mono", "Fira Code", "Monaco", "Consolas"];
    let cur_fam = prefs.log_viewer.effective_font_family();
    let is_default_fam = cur_fam.eq_ignore_ascii_case(crate::theme::MONO_FONT);
    let oa_reset = on_action.clone();

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div().flex().flex_col().gap(px(4.0))
                .child(div().text_size(px(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Log Viewer"))
                .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child("Settings for the log viewer used when streaming logs from pods and containers. UI font stays fixed.")),
        )
        .child(setting_row(
            "Font Size",
            div().flex().gap(px(4.0)).children(font_sizes.iter().copied().map(|sz| {
                let oa = on_action.clone();
                let active = (prefs.log_viewer.font_size - sz).abs() < 0.5;
                seg_btn(
                    gpui::SharedString::from(format!("lv-sz-{sz}")),
                    format!("{sz:.0}px"),
                    active,
                    theme,
                )
                .on_click(cx.listener(move |_, _, w, cx| oa(ModalAction::SetLogFontSize(sz), w, cx)))
            })),
            theme,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(div().text_size(px(12.5)).text_color(theme.text_default).child("Font Family"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w(px(260.0))
                                        .h(px(30.0))
                                        .px(px(9.0))
                                        .rounded(px(6.0))
                                        .bg(theme.bg_default)
                                        .border_1()
                                        .border_color(theme.border_default)
                                        .flex()
                                        .items_center()
                                        .child(div().flex_1().min_w_0().child(state.log_font_family_input.clone())),
                                )
                                .when(!is_default_fam, |el| {
                                    el.child(
                                        btn_outline("lv-ff-reset", "Reset", theme)
                                            .h(px(30.0))
                                            .on_click(cx.listener(move |_, _, w, cx| {
                                                oa_reset(ModalAction::SetLogFontFamily(crate::theme::MONO_FONT.to_string()), w, cx);
                                            })),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .gap(px(5.0))
                        .children(font_families.iter().copied().map(|fam| {
                            let oa = on_action.clone();
                            let active = cur_fam.eq_ignore_ascii_case(fam);
                            let fam_s = fam.to_string();
                            div()
                                .id(gpui::SharedString::from(format!("lv-ff-{fam}")))
                                .px(px(8.5))
                                .py(px(3.5))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(if active { theme.brand_500 } else { theme.border_default })
                                .bg(if active { theme.brand_subtle } else { theme.bg_default })
                                .text_color(if active { theme.brand_400 } else { theme.text_muted })
                                .text_size(px(11.0))
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, w, cx| oa(ModalAction::SetLogFontFamily(fam_s.clone()), w, cx)))
                                .child(fam)
                        })),
                ),
        )
        .child(
            div()
                .p(px(12.0))
                .rounded(px(8.0))
                .bg(theme.terminal_bg)
                .border_1()
                .border_color(theme.border_default)
                .font_family(gpui::SharedString::from(cur_fam.to_string()))
                .text_size(px(prefs.log_viewer.font_size.clamp(10.0, 24.0)))
                .text_color(theme.terminal_fg)
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child("2026-12-23T18:00:01Z INFO  server listening on 0.0.0.0:8080")
                .child("2026-12-23T18:00:04Z WARN  retrying upstream healthcheck (attempt 2/5)"),
        )
}

fn render_settings_terminal(
    state: &ModalState,
    prefs: &Preferences,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    let font_sizes: &[f32] = &[11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 18.0];
    let font_families: &[&str] = &["JetBrains Mono", "Menlo", "SF Mono", "Fira Code", "Monaco", "Consolas"];
    let cur_fam = prefs.terminal.effective_font_family();
    let is_default_fam = cur_fam.eq_ignore_ascii_case(crate::theme::MONO_FONT);
    let oa_reset = on_action.clone();

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div().flex().flex_col().gap(px(4.0))
                .child(div().text_size(px(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Terminal"))
                .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child("Integrated PTY terminal dock for local shells, pod exec, and node debug shells.")),
        )
        .child(setting_row(
            "Font Size",
            div().flex().gap(px(4.0)).children(font_sizes.iter().copied().map(|sz| {
                let oa = on_action.clone();
                let active = (prefs.terminal.font_size - sz).abs() < 0.5;
                seg_btn(
                    gpui::SharedString::from(format!("tm-sz-{sz}")),
                    format!("{sz:.0}px"),
                    active,
                    theme,
                )
                .on_click(cx.listener(move |_, _, w, cx| oa(ModalAction::SetTerminalFontSize(sz), w, cx)))
            })),
            theme,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(div().text_size(px(12.5)).text_color(theme.text_default).child("Font Family"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w(px(260.0))
                                        .h(px(30.0))
                                        .px(px(9.0))
                                        .rounded(px(6.0))
                                        .bg(theme.bg_default)
                                        .border_1()
                                        .border_color(theme.border_default)
                                        .flex()
                                        .items_center()
                                        .child(div().flex_1().min_w_0().child(state.term_font_family_input.clone())),
                                )
                                .when(!is_default_fam, |el| {
                                    el.child(
                                        btn_outline("tm-ff-reset", "Reset", theme)
                                            .h(px(30.0))
                                            .on_click(cx.listener(move |_, _, w, cx| {
                                                oa_reset(ModalAction::SetTerminalFontFamily(crate::theme::MONO_FONT.to_string()), w, cx);
                                            })),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .gap(px(5.0))
                        .children(font_families.iter().copied().map(|fam| {
                            let oa = on_action.clone();
                            let active = cur_fam.eq_ignore_ascii_case(fam);
                            let fam_s = fam.to_string();
                            div()
                                .id(gpui::SharedString::from(format!("tm-ff-{fam}")))
                                .px(px(8.5))
                                .py(px(3.5))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(if active { theme.brand_500 } else { theme.border_default })
                                .bg(if active { theme.brand_subtle } else { theme.bg_default })
                                .text_color(if active { theme.brand_400 } else { theme.text_muted })
                                .text_size(px(11.0))
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, w, cx| oa(ModalAction::SetTerminalFontFamily(fam_s.clone()), w, cx)))
                                .child(fam)
                        })),
                ),
        )
        .child(
            div()
                .p(px(12.0))
                .rounded(px(8.0))
                .bg(theme.terminal_bg)
                .border_1()
                .border_color(theme.border_default)
                .font_family(gpui::SharedString::from(cur_fam.to_string()))
                .text_size(px(prefs.terminal.font_size.clamp(10.0, 24.0)))
                .text_color(theme.terminal_fg)
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child("$ kubectl get pods -n kube-system")
                .child("coredns-5dd5756b68-9x2kl   1/1   Running   0   1d 7h"),
        )
        .child(div().h(px(1.0)).bg(theme.border_subtle))
        .child(setting_row(
            "Default Shell",
            div().font_family(crate::theme::MONO_FONT).text_size(px(12.0)).text_color(theme.text_default).child(shell),
            theme,
        ))
        .child(setting_row(
            "Context Environment",
            div().font_family(crate::theme::MONO_FONT).text_size(px(11.5)).text_color(theme.text_subtle).child("SKIFF_CONTEXT & KUBECONFIG injected automatically"),
            theme,
        ))
        .child(setting_row(
            "Toggle Shortcut",
            key_hint(&[crate::theme::PRIMARY_KEY_LABEL, "`"], theme),
            theme,
        ))
}

fn render_settings_shortcuts_pane(theme: &ThemePalette) -> impl IntoElement {
    let p = crate::theme::PRIMARY_KEY_LABEL;
    let create_keys: &[&str] = if cfg!(target_os = "macos") {
        &["⌘", "⇧", "C"]
    } else {
        &["Ctrl", "Shift", "N"]
    };
    let items: &[(&[&str], &str)] = &[
        (&[p, "K"], "Open Command Palette (Tab on resource to search instances)"),
        (create_keys, "Create Resource"),
        (&[p, "T"], "Duplicate Current Tab"),
        (&[p, "W"], "Close Current Tab"),
        (&[p, "["], "Navigate Back"),
        (&[p, "]"], "Navigate Forward"),
        (&[p, "O"], "Back to Context Selector"),
        (&[p, "`"], "Toggle In-App Terminal"),
        (&[p, ","], "Open Settings"),
        (&[p, "/"], "Show Keyboard Shortcuts"),
        (&["G", "O"], "Go to Health Overview"),
        (&["G", "R"], "Go to Resources Overview"),
        (&["G", "N"], "Go to Nodes"),
        (&["G", "D"], "Go to Deployments"),
        (&["G", "P"], "Go to Pods"),
        (&["G", "S"], "Go to Services"),
        (&["G", "H"], "Go to Helm Releases"),
        (&["G", "C"], "Go to ConfigMaps"),
        (&["G", "T"], "Go to Secrets"),
        (&["G", "V"], "Go to Persistent Volume Claims"),
    ];

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div().flex().flex_col().gap(px(4.0))
                .child(div().text_size(px(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Keyboard Shortcuts"))
                .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child("Fast keyboard-driven navigation across clusters and resources.")),
        )
        .child(
            div().flex().flex_col().gap(px(4.0)).children(items.iter().map(|(keys, desc)| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .py(px(5.5))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .child(div().text_size(px(12.0)).text_color(theme.text_muted).child(*desc))
                    .child(key_hint(keys, theme))
            })),
        )
}

fn render_settings_update_pane(
    prefs: &Preferences,
    update_state: &UpdateState,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_ac1 = on_action.clone();
    let oa_ac2 = on_action.clone();
    let oa_chk = on_action.clone();
    let oa_upd = on_action;

    let (upd_status_text, upd_status_color, has_update, is_busy) = match update_state {
        UpdateState::Idle => (format!("v{CURRENT_VERSION}"), theme.text_subtle, false, false),
        UpdateState::Checking => ("Checking…".to_string(), theme.text_subtle, false, true),
        UpdateState::UpToDate => (format!("v{CURRENT_VERSION} (Up to date)"), theme.success_text, false, false),
        UpdateState::Available(info) => (format!("v{} available", info.version), theme.brand_400, true, false),
        UpdateState::Downloading { info, downloaded, total } => {
            let pct = total
                .filter(|&t| t > 0)
                .map(|t| format!(" ({:.0}%)", (*downloaded as f64 / t as f64) * 100.0))
                .unwrap_or_default();
            (format!("Downloading v{}{}", info.version, pct), theme.brand_400, true, true)
        }
        UpdateState::Installing(info) => (format!("Installing v{}…", info.version), theme.brand_400, true, true),
        UpdateState::Error(msg) => (format!("Check failed: {msg}"), theme.danger_text, false, false),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div().flex().flex_col().gap(px(4.0))
                .child(div().text_size(px(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child("Updates"))
                .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child(format!("Current version: Skiff v{CURRENT_VERSION}"))),
        )
        .child(setting_row(
            "Auto Check Updates",
            div().flex().gap(px(6.0))
                .child(seg_btn("au-on", "On", prefs.auto_check_updates, theme).on_click(cx.listener(move |_, _, w, cx| oa_ac1(ModalAction::SetAutoCheckUpdates(true), w, cx))))
                .child(seg_btn("au-off", "Off", !prefs.auto_check_updates, theme).on_click(cx.listener(move |_, _, w, cx| oa_ac2(ModalAction::SetAutoCheckUpdates(false), w, cx)))),
            theme,
        ))
        .child(setting_row(
            "Status",
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().text_size(px(12.0)).text_color(upd_status_color).child(upd_status_text))
                .when(has_update, |el| {
                    el.child(btn_primary("st-open-upd", "View Update", theme).h(px(28.0)).px(px(10.0)).text_size(px(12.0)).on_click(cx.listener(move |_, _, w, cx| {
                        oa_upd(ModalAction::OpenUpdateModal, w, cx);
                    })))
                })
                .when(!has_update, |el| {
                    el.child(
                        btn_outline("st-check-upd", if is_busy { "Checking…" } else { "Check Now" }, theme)
                            .h(px(28.0))
                            .px(px(10.0))
                            .text_size(px(12.0))
                            .when(!is_busy, |b| {
                                b.on_click(cx.listener(move |_, _, w, cx| {
                                    oa_chk(ModalAction::CheckForUpdates, w, cx);
                                }))
                            }),
                    )
                }),
            theme,
        ))
}

fn format_bytes_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn render_update_modal(
    update_state: &UpdateState,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_close = on_action.clone();
    let oa_install = on_action.clone();
    let oa_skip = on_action.clone();
    let oa_open_gh = on_action.clone();
    let oa_retry = on_action.clone();

    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .p(px(18.0));

    match update_state {
        UpdateState::Available(info) => {
            let ver = info.version.clone();
            let subtitle = match &info.pub_date {
                Some(d) if !d.is_empty() => format!("v{CURRENT_VERSION} → v{} · {d}", info.version),
                _ => format!("v{CURRENT_VERSION} → v{}", info.version),
            };
            let notes_text = if info.notes.trim().is_empty() {
                "No release notes provided.".to_string()
            } else {
                info.notes.clone()
            };
            let has_asset = info.asset.is_some();

            body = body
                .child(modal_header("Update Available", &subtitle, theme, oa_close.clone(), cx))
                .child(
                    div()
                        .id("update-notes-scroll")
                        .max_h(px(260.0))
                        .overflow_y_scroll()
                        .p(px(12.0))
                        .rounded(px(7.0))
                        .bg(theme.bg_subtle)
                        .border_1()
                        .border_color(theme.border_default)
                        .font_family(crate::theme::MONO_FONT)
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child(notes_text),
                )
                .when(!has_asset, |el| {
                    el.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.warning_text)
                            .child("No prebuilt archive matched this platform in latest.json. Download manually from GitHub Releases."),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(btn_ghost("upd-skip", theme).on_click(cx.listener(move |_, _, w, cx| {
                                    oa_skip(ModalAction::SkipUpdateVersion(ver.clone()), w, cx);
                                })).child("Skip Version"))
                                .child(btn_ghost("upd-gh", theme).on_click(cx.listener(move |_, _, w, cx| {
                                    oa_open_gh(ModalAction::OpenReleasesPage, w, cx);
                                })).child("GitHub Release")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(btn_ghost("upd-later", theme).on_click(cx.listener(move |_, _, w, cx| {
                                    oa_close(ModalAction::Close, w, cx);
                                })).child("Later"))
                                .when(has_asset, |el| {
                                    el.child(btn_primary("upd-install", "Update & Restart", theme).on_click(cx.listener(move |_, _, w, cx| {
                                        oa_install(ModalAction::StartUpdateInstall, w, cx);
                                    })))
                                }),
                        ),
                );
        }
        UpdateState::Downloading { info, downloaded, total } => {
            let ratio = total
                .filter(|&t| t > 0)
                .map(|t| (*downloaded as f32 / t as f32).clamp(0.0, 1.0))
                .unwrap_or(0.0);
            let progress_label = match total {
                Some(t) if *t > 0 => format!(
                    "Downloading v{}… {} / {} ({:.0}%)",
                    info.version,
                    format_bytes_mb(*downloaded),
                    format_bytes_mb(*t),
                    ratio * 100.0
                ),
                _ => format!("Downloading v{}… {}", info.version, format_bytes_mb(*downloaded)),
            };
            body = body
                .child(modal_header("Downloading Update", &format!("v{CURRENT_VERSION} → v{}", info.version), theme, oa_close, cx))
                .child(div().text_size(px(12.5)).text_color(theme.text_muted).child(progress_label))
                .child(
                    div()
                        .w_full()
                        .h(px(8.0))
                        .rounded(px(999.0))
                        .bg(theme.bg_muted)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(px(524.0 * ratio))
                                .bg(theme.brand_500),
                        ),
                );
        }
        UpdateState::Installing(info) => {
            body = body
                .child(modal_header("Installing Update", &format!("v{}", info.version), theme, oa_close, cx))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(theme.text_muted)
                        .child("Verifying SHA-256 checksum, replacing binary, and restarting Skiff…"),
                );
        }
        UpdateState::Checking => {
            body = body
                .child(modal_header("Check for Updates", &format!("Current version: v{CURRENT_VERSION}"), theme, oa_close, cx))
                .child(div().text_size(px(12.5)).text_color(theme.text_muted).child("Checking GitHub Releases…"));
        }
        UpdateState::UpToDate | UpdateState::Idle => {
            body = body
                .child(modal_header("Skiff is Up to Date", &format!("Current version: v{CURRENT_VERSION}"), theme, oa_close.clone(), cx))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.0))
                        .child(btn_outline("upd-recheck", "Check Again", theme).on_click(cx.listener(move |_, _, w, cx| {
                            oa_retry(ModalAction::CheckForUpdates, w, cx);
                        })))
                        .child(btn_primary("upd-ok", "Close", theme).on_click(cx.listener(move |_, _, w, cx| {
                            oa_close(ModalAction::Close, w, cx);
                        }))),
                );
        }
        UpdateState::Error(msg) => {
            body = body
                .child(modal_header("Update Failed", &format!("Current version: v{CURRENT_VERSION}"), theme, oa_close.clone(), cx))
                .child(
                    div()
                        .p(px(12.0))
                        .rounded(px(7.0))
                        .bg(theme.danger_bg_subtle)
                        .border_1()
                        .border_color(theme.danger_border_subtle)
                        .text_size(px(12.0))
                        .text_color(theme.danger_text)
                        .child(msg.clone()),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.0))
                        .child(btn_ghost("upd-err-gh", theme).on_click(cx.listener(move |_, _, w, cx| {
                            oa_open_gh(ModalAction::OpenReleasesPage, w, cx);
                        })).child("Open GitHub Releases"))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(btn_outline("upd-err-retry", "Retry", theme).on_click(cx.listener(move |_, _, w, cx| {
                                    oa_retry(ModalAction::CheckForUpdates, w, cx);
                                })))
                                .child(btn_ghost("upd-err-close", theme).on_click(cx.listener(move |_, _, w, cx| {
                                    oa_close(ModalAction::Close, w, cx);
                                })).child("Close")),
                        ),
                );
        }
    }

    body
}

fn render_shortcuts(
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let p = crate::theme::PRIMARY_KEY_LABEL;
    let create_keys: &[&str] = if cfg!(target_os = "macos") {
        &["⌘", "⇧", "C"]
    } else {
        &["Ctrl", "Shift", "N"]
    };
    let items: &[(&[&str], &str)] = &[
        (&[p, "K"], "Open Command Palette"),
        (create_keys, "Create Resource"),
        (&[p, "W"], "Close Current Tab"),
        (&[p, "`"], "Toggle In-App Terminal"),
        (&[p, ","], "Open Settings"),
        (&[p, "/"], "Show Keyboard Shortcuts"),
        (&["G", "O"], "Go to Health Overview"),
        (&["G", "R"], "Go to Resources Overview"),
        (&["G", "N"], "Go to Nodes"),
        (&["G", "D"], "Go to Deployments"),
        (&["G", "P"], "Go to Pods"),
        (&["G", "S"], "Go to Services"),
        (&["G", "H"], "Go to Helm Releases"),
        (&["G", "C"], "Go to ConfigMaps"),
        (&["G", "T"], "Go to Secrets"),
        (&["G", "V"], "Go to Persistent Volume Claims"),
    ];

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(18.0))
        .child(modal_header("Keyboard Shortcuts", "Quick navigation and actions", theme, on_action, cx))
        .child(
            div()
                .id("sc-list")
                .max_h(px(400.0))
                .overflow_y_scroll()
                .child(
                    div().w_full().flex().flex_col().gap(px(4.0)).children(
                        items.iter().map(|(keys, desc)| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .py(px(6.0))
                                .px(px(6.0))
                                .rounded(px(5.0))
                                .child(div().text_size(px(12.5)).text_color(theme.text_muted).child(*desc))
                                .child(key_hint(keys, theme))
                        }),
                    ),
                ),
        )
}

fn modal_header(
    title: &str,
    subtitle: &str,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> gpui::Div {
    div()
        .flex()
        .items_start()
        .justify_between()
        .pb(px(12.0))
        .border_b_1()
        .border_color(theme.border_default)
        .child(
            div().flex().flex_col().gap(px(2.0))
                .child(div().text_size(px(18.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(title.to_string()))
                .child(div().text_size(px(12.0)).text_color(theme.text_subtle).child(subtitle.to_string())),
        )
        .child(
            btn_ghost("modal-x-btn", theme)
                .size(px(26.0))
                .p_0()
                .on_click(cx.listener(move |_, _, w, cx| on_action(ModalAction::Close, w, cx)))
                .child(icon_svg("icons/x.svg", 16.0, theme.icon_muted)),
        )
}

fn setting_row(label: &str, control: impl IntoElement, theme: &ThemePalette) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .py(px(5.0))
        .child(div().text_size(px(13.5)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(label.to_string()))
        .child(control)
}

fn seg_btn(
    id: impl Into<gpui::SharedString>,
    label: impl Into<gpui::SharedString>,
    active: bool,
    theme: &ThemePalette,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .h(px(28.0))
        .flex()
        .items_center()
        .px(px(10.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(if active { theme.brand_500 } else { theme.border_default })
        .bg(if active { theme.brand_subtle } else { theme.bg_default })
        .text_color(if active { theme.brand_400 } else { theme.text_muted })
        .text_size(px(12.0))
        .cursor_pointer()
        .child(label.into())
}
