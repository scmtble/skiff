use crate::k8s::portforward::PortForwardEntry;
use crate::k8s::resources::{CrdSpec, ResourceSpec, builtin_nav_groups};
use crate::preferences::{InitialView, Preferences, StartupBehaviour};
use crate::theme::{ThemeMode, ThemePalette};
use crate::ui::code_editor::CodeEditor;
use crate::ui::components::{
    btn_danger, btn_ghost, btn_outline, btn_primary, chip, icon_svg, key_hint, status_dot,
};
use crate::ui::text_input::TextInput;
use crate::updater::{CURRENT_VERSION, UpdateState};
use crate::views::types::{ActiveModal, DeleteTarget, YAML_TEMPLATES, spec_icon};
use gpui::{ClipboardItem, Context, Entity, div, prelude::*, px};

pub enum ModalAction {
    Close,
    NavigatePath(String),
    GoHome,
    CycleTheme,
    OpenTerminal,
    OpenCreateResource,
    OpenPortForwards,
    OpenSettings,
    ApplyCreateYaml { context: String, yaml: String },
    StartPortForward { context: String, namespace: String, kind: String, name: String, local_port: u16, target_port: u16 },
    StopPortForward(String),
    ConfirmScale { context: String, namespace: String, spec: ResourceSpec, name: String, replicas: i32 },
    ConfirmDelete(Vec<DeleteTarget>),
    UnlockContexts(Vec<String>),
    SaveWorkspace { id: Option<String>, name: String, contexts: Vec<String> },
    SetTheme(ThemeMode),
    SetInitialView(InitialView),
    SetStartupBehaviour(StartupBehaviour),
    SetLogFontSize(f32),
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
    pub create_editor: Entity<CodeEditor>,
    pub pf_local_input: Entity<TextInput>,
    pub pf_target_input: Entity<TextInput>,
    pub ws_name_input: Entity<TextInput>,
    pub scale_value: i32,
}

impl ModalState {
    pub fn new(theme: ThemePalette, cx: &mut Context<crate::views::app::SkiffApp>) -> Self {
        Self {
            cmd_input: cx.new(|cx| TextInput::new("Type a command or resource…", theme, cx)),
            cmd_selected_idx: 0,
            create_editor: cx.new(|cx| CodeEditor::new(YAML_TEMPLATES[0].1, theme, cx)),
            pf_local_input: cx.new(|cx| TextInput::new("Auto (0)", theme, cx)),
            pf_target_input: cx.new(|cx| TextInput::new("80", theme, cx)),
            ws_name_input: cx.new(|cx| TextInput::new("Workspace name…", theme, cx)),
            scale_value: 1,
        }
    }

    pub fn sync_theme(&self, theme: ThemePalette, cx: &mut Context<crate::views::app::SkiffApp>) {
        self.cmd_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.create_editor.update(cx, |e, cx| { e.theme = theme; cx.notify(); });
        self.pf_local_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.pf_target_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
        self.ws_name_input.update(cx, |i, cx| { i.theme = theme; cx.notify(); });
    }
}

pub fn render_modal_overlay(
    modal: &ActiveModal,
    state: &ModalState,
    prefs: &Preferences,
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
        ActiveModal::CreateResource { .. } => 720.0,
        ActiveModal::PortForwards { .. } => 620.0,
        ActiveModal::CommandPalette => 560.0,
        ActiveModal::Settings | ActiveModal::Shortcuts | ActiveModal::Update => 560.0,
        _ => 440.0,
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
            render_scale_modal(state, context, namespace, spec, name, theme, on_action.clone(), cx).into_any_element()
        }
        ActiveModal::DeleteConfirm { targets } => {
            render_delete_confirm(targets, prefs, theme, on_action.clone(), cx).into_any_element()
        }
        ActiveModal::WorkspaceEditor { existing, contexts } => {
            render_workspace_editor(state, existing.as_ref().map(|w| w.id.clone()), contexts, theme, on_action.clone(), cx).into_any_element()
        }
        ActiveModal::Settings => render_settings(prefs, update_state, theme, on_action.clone(), cx).into_any_element(),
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
                .max_h(px(640.0))
                .bg(theme.bg_card)
                .border_1()
                .border_color(theme.border_strong)
                .rounded(px(12.0))
                .shadow_lg()
                .overflow_hidden()
                .flex()
                .flex_col()
                .on_click(|_, _, cx| {
                    cx.stop_propagation();
                })
                .child(inner),
        )
}

pub fn command_palette_entries(query: &str, crds: &[CrdSpec]) -> Vec<(&'static str, String, String, ModalAction)> {
    let q = query.trim().to_lowercase();
    let mut entries: Vec<(&'static str, String, String, ModalAction)> = vec![
        ("icons/activity.svg", "Health Overview".into(), "Overview".into(), ModalAction::NavigatePath("health".into())),
        ("icons/cpu.svg", "Resources Overview".into(), "Overview".into(), ModalAction::NavigatePath("resources".into())),
    ];
    for g in builtin_nav_groups() {
        for item in g.items {
            entries.push((spec_icon(&item.kind), item.title, g.label.to_string(), ModalAction::NavigatePath(item.path)));
        }
    }
    for crd in crds.iter().take(40) {
        entries.push(("icons/puzzle.svg", crd.kind.clone(), crd.group.clone(), ModalAction::NavigatePath(crd.path())));
    }
    entries.push(("icons/plus.svg", "Create Resource".into(), "Action".into(), ModalAction::OpenCreateResource));
    entries.push(("icons/terminal.svg", "Open Terminal".into(), "Action".into(), ModalAction::OpenTerminal));
    entries.push(("icons/plug.svg", "Port Forwards".into(), "Action".into(), ModalAction::OpenPortForwards));
    entries.push(("icons/settings.svg", "Settings".into(), "Action".into(), ModalAction::OpenSettings));
    entries.push(("icons/download.svg", "Check for Updates".into(), "Action".into(), ModalAction::CheckForUpdates));
    entries.push(("icons/sun.svg", "Toggle Theme".into(), "Action".into(), ModalAction::CycleTheme));
    entries.push(("icons/arrow-left.svg", "Back to Context Selector".into(), "Action".into(), ModalAction::GoHome));

    entries
        .into_iter()
        .filter(|(_, label, cat, _)| q.is_empty() || label.to_lowercase().contains(&q) || cat.to_lowercase().contains(&q))
        .take(24)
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
    let filtered = command_palette_entries(&q, crds);
    let sel_idx = if filtered.is_empty() {
        0
    } else {
        state.cmd_selected_idx.min(filtered.len() - 1)
    };

    let mut list = div().id("cmd-list").max_h(px(380.0)).overflow_y_scroll().p(px(6.0));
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
        for (i, (icon, label, cat, act)) in filtered.into_iter().enumerate() {
            let is_sel = i == sel_idx;
            let oa = on_action.clone();
            let oa_act = clone_modal_nav(&act);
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
                        let action = clone_modal_nav(&oa_act);
                        oa(action, window, cx);
                    }))
                    .child(
                        div().flex().items_center().gap(px(9.0))
                            .child(icon_svg(icon, 14.0, if is_sel { theme.brand_400 } else { theme.icon_muted }))
                            .child(div().text_size(px(12.5)).text_color(if is_sel { theme.text_strong } else { theme.text_default }).child(label)),
                    )
                    .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child(cat)),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(theme.border_subtle)
                .child(icon_svg("icons/search.svg", 16.0, theme.icon_muted))
                .child(div().flex_1().child(state.cmd_input.clone()))
                .child(key_hint(&["Esc"], theme)),
        )
        .child(list)
}

fn clone_modal_nav(a: &ModalAction) -> ModalAction {
    match a {
        ModalAction::NavigatePath(p) => ModalAction::NavigatePath(p.clone()),
        ModalAction::GoHome => ModalAction::GoHome,
        ModalAction::CycleTheme => ModalAction::CycleTheme,
        ModalAction::OpenTerminal => ModalAction::OpenTerminal,
        ModalAction::OpenCreateResource => ModalAction::OpenCreateResource,
        ModalAction::OpenPortForwards => ModalAction::OpenPortForwards,
        ModalAction::OpenSettings => ModalAction::OpenSettings,
        _ => ModalAction::Close,
    }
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

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(16.0))
        .child(modal_header("Create Resource", &format!("Target cluster: {ctx_name}"), theme, oa_close.clone(), cx))
        .child(tmpl_row)
        .child(div().h(px(340.0)).w_full().child(state.create_editor.clone()))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.0))
                .child(btn_ghost("cr-cancel", theme).on_click(cx.listener(move |_, _, w, cx| oa_close(ModalAction::Close, w, cx))).child("Cancel"))
                .child(
                    btn_primary("cr-apply", "Create / Apply", theme).on_click(cx.listener(move |this, _, w, cx| {
                        let yaml = this.modal_state.create_editor.read(cx).value();
                        oa_apply(ModalAction::ApplyCreateYaml { context: ctx_name.clone(), yaml }, w, cx);
                    })),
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

    let mut list = div().flex().flex_col().gap(px(6.0)).max_h(px(280.0)).id("pf-list").overflow_y_scroll();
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
                                    .h(px(24.0))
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
        .child(list)
}

fn render_scale_modal(
    state: &ModalState,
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
    let (c, ns, sp, nm) = (context.to_string(), namespace.to_string(), spec.clone(), name.to_string());
    let val = state.scale_value;

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .p(px(18.0))
        .child(modal_header(&format!("Scale {}", spec.kind), &format!("{namespace}/{name}"), theme, oa_close.clone(), cx))
        .child(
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
        .child(
            div().flex().justify_end().gap(px(8.0))
                .child(btn_ghost("sc-cancel", theme).on_click(cx.listener(move |_, _, w, cx| oa_close(ModalAction::Close, w, cx))).child("Cancel"))
                .child(btn_primary("sc-ok", "Apply Replicas", theme).on_click(cx.listener(move |this, _, w, cx| {
                    oa_ok(ModalAction::ConfirmScale { context: c.clone(), namespace: ns.clone(), spec: sp.clone(), name: nm.clone(), replicas: this.modal_state.scale_value }, w, cx);
                }))),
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

fn render_settings(
    prefs: &Preferences,
    update_state: &UpdateState,
    theme: &ThemePalette,
    on_action: impl Fn(ModalAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    cx: &mut Context<crate::views::app::SkiffApp>,
) -> impl IntoElement {
    let oa_close = on_action.clone();
    let oa_t1 = on_action.clone();
    let oa_t2 = on_action.clone();
    let oa_t3 = on_action.clone();
    let oa_iv1 = on_action.clone();
    let oa_iv2 = on_action.clone();
    let oa_iv3 = on_action.clone();
    let oa_sb1 = on_action.clone();
    let oa_sb2 = on_action.clone();
    let oa_f1 = on_action.clone();
    let oa_f2 = on_action.clone();
    let oa_ac1 = on_action.clone();
    let oa_ac2 = on_action.clone();
    let oa_chk = on_action.clone();
    let oa_upd = on_action.clone();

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
        .p(px(18.0))
        .child(modal_header("Settings", "Preferences saved to ~/.config/skiff/preferences.json", theme, oa_close, cx))
        .child(setting_row(
            "Theme",
            div().flex().gap(px(6.0))
                .child(seg_btn("st-auto", "Auto", prefs.theme == ThemeMode::Auto, theme).on_click(cx.listener(move |_, _, w, cx| oa_t1(ModalAction::SetTheme(ThemeMode::Auto), w, cx))))
                .child(seg_btn("st-dark", "Dark", prefs.theme == ThemeMode::Dark, theme).on_click(cx.listener(move |_, _, w, cx| oa_t2(ModalAction::SetTheme(ThemeMode::Dark), w, cx))))
                .child(seg_btn("st-light", "Light", prefs.theme == ThemeMode::Light, theme).on_click(cx.listener(move |_, _, w, cx| oa_t3(ModalAction::SetTheme(ThemeMode::Light), w, cx)))),
            theme,
        ))
        .child(setting_row(
            "Initial View",
            div().flex().gap(px(6.0))
                .child(seg_btn("iv-health", "Health", prefs.initial_view == InitialView::Health, theme).on_click(cx.listener(move |_, _, w, cx| oa_iv1(ModalAction::SetInitialView(InitialView::Health), w, cx))))
                .child(seg_btn("iv-dep", "Deployments", prefs.initial_view == InitialView::Deployments, theme).on_click(cx.listener(move |_, _, w, cx| oa_iv2(ModalAction::SetInitialView(InitialView::Deployments), w, cx))))
                .child(seg_btn("iv-pod", "Pods", prefs.initial_view == InitialView::Pods, theme).on_click(cx.listener(move |_, _, w, cx| oa_iv3(ModalAction::SetInitialView(InitialView::Pods), w, cx)))),
            theme,
        ))
        .child(setting_row(
            "On Startup",
            div().flex().gap(px(6.0))
                .child(seg_btn("sb-sel", "Context Selector", prefs.startup_behaviour == StartupBehaviour::ContextSelector, theme).on_click(cx.listener(move |_, _, w, cx| oa_sb1(ModalAction::SetStartupBehaviour(StartupBehaviour::ContextSelector), w, cx))))
                .child(seg_btn("sb-prev", "Previous Context", prefs.startup_behaviour == StartupBehaviour::PreviousContext, theme).on_click(cx.listener(move |_, _, w, cx| oa_sb2(ModalAction::SetStartupBehaviour(StartupBehaviour::PreviousContext), w, cx)))),
            theme,
        ))
        .child(setting_row(
            "Log Font Size",
            div().flex().items_center().gap(px(8.0))
                .child(btn_outline("lf-dec", "−", theme).h(px(26.0)).on_click(cx.listener(move |this, _, w, cx| {
                    oa_f1(ModalAction::SetLogFontSize((this.prefs.log_viewer.font_size - 1.0).max(10.0)), w, cx);
                })))
                .child(div().text_size(px(12.5)).text_color(theme.text_default).child(format!("{:.0}px", prefs.log_viewer.font_size)))
                .child(btn_outline("lf-inc", "+", theme).h(px(26.0)).on_click(cx.listener(move |this, _, w, cx| {
                    oa_f2(ModalAction::SetLogFontSize((this.prefs.log_viewer.font_size + 1.0).min(20.0)), w, cx);
                }))),
            theme,
        ))
        .child(setting_row(
            "Auto Check Updates",
            div().flex().gap(px(6.0))
                .child(seg_btn("au-on", "On", prefs.auto_check_updates, theme).on_click(cx.listener(move |_, _, w, cx| oa_ac1(ModalAction::SetAutoCheckUpdates(true), w, cx))))
                .child(seg_btn("au-off", "Off", !prefs.auto_check_updates, theme).on_click(cx.listener(move |_, _, w, cx| oa_ac2(ModalAction::SetAutoCheckUpdates(false), w, cx)))),
            theme,
        ))
        .child(setting_row(
            "Updates",
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .max_w(px(210.0))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(px(12.0))
                        .text_color(upd_status_color)
                        .child(upd_status_text),
                )
                .when(has_update, |el| {
                    el.child(btn_primary("st-open-upd", "View Update", theme).h(px(26.0)).on_click(cx.listener(move |_, _, w, cx| {
                        oa_upd(ModalAction::OpenUpdateModal, w, cx);
                    })))
                })
                .when(!has_update, |el| {
                    el.child(
                        btn_outline("st-check-upd", if is_busy { "Checking…" } else { "Check Now" }, theme)
                            .h(px(26.0))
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
            div().flex().flex_col().gap(px(4.0)).id("sc-list").max_h(px(400.0)).overflow_y_scroll().children(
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
        .pb(px(10.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .child(
            div().flex().flex_col().gap(px(2.0))
                .child(div().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text_strong).child(title.to_string()))
                .child(div().text_size(px(11.5)).text_color(theme.text_subtle).child(subtitle.to_string())),
        )
        .child(
            btn_ghost("modal-x-btn", theme)
                .px(px(4.0))
                .on_click(cx.listener(move |_, _, w, cx| on_action(ModalAction::Close, w, cx)))
                .child(icon_svg("icons/x.svg", 15.0, theme.icon_muted)),
        )
}

fn setting_row(label: &str, control: impl IntoElement, theme: &ThemePalette) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .py(px(4.0))
        .child(div().text_size(px(12.5)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_default).child(label.to_string()))
        .child(control)
}

fn seg_btn(id: &'static str, label: &'static str, active: bool, theme: &ThemePalette) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(if active { theme.brand_500 } else { theme.border_default })
        .bg(if active { theme.brand_subtle } else { theme.bg_default })
        .text_color(if active { theme.brand_400 } else { theme.text_muted })
        .text_size(px(11.5))
        .cursor_pointer()
        .child(label)
}
