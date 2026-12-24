use crate::k8s::terminal::{TerminalSession, TerminalTarget};
use crate::preferences::TerminalPrefs;
use crate::theme::ThemePalette;
use crate::ui::ansi::vt100_color_to_hsla;
use crate::ui::components::{btn_ghost, icon_svg};
use async_channel::Receiver;
use gpui::{
    AnimationExt, Bounds, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    SharedString, SpringAnimation, SpringConfig, SpringPlayback, canvas, div, font, prelude::*, px,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

const TERM_PAD_X_PX: f32 = 10.0;
const TERM_PAD_Y_PX: f32 = 6.0;

#[derive(Debug, Clone)]
pub enum TerminalDockEvent {
    OpenUpdateModal,
}

pub struct TerminalDock {
    focus_handle: FocusHandle,
    sessions: Vec<Arc<TerminalSession>>,
    active_idx: usize,
    expanded: bool,
    height_px: f32,
    last_cols: u16,
    last_rows: u16,
    dragging_resize: bool,
    drag_start_y: f32,
    drag_start_height: f32,
    sel_anchor: Option<(usize, usize)>,
    sel_head: Option<(usize, usize)>,
    selecting: bool,
    #[allow(dead_code)]
    selection_copied: bool,
    copied_notice_until: Option<std::time::Instant>,
    cell_width_px: f32,
    screen_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    wake_tx: async_channel::Sender<()>,
    _wake_task: gpui::Task<()>,
    pub theme: ThemePalette,
    font_size: f32,
    font_family: String,
    pub active_port_forwards: usize,
    pub connected_clusters: usize,
    pub available_update_version: Option<String>,
    last_error: Option<String>,
}

impl EventEmitter<TerminalDockEvent> for TerminalDock {}

impl TerminalDock {
    pub fn new(theme: ThemePalette, prefs: &TerminalPrefs, saved_height_px: f32, cx: &mut Context<Self>) -> Self {
        let (wake_tx, wake_rx): (async_channel::Sender<()>, Receiver<()>) = async_channel::unbounded();
        let wake_task = cx.spawn(async move |this, cx| {
            while wake_rx.recv().await.is_ok() {
                let ok = this.update(cx, |_, cx| {
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        });
        let init_h = saved_height_px.clamp(120.0, 640.0);

        Self {
            focus_handle: cx.focus_handle(),
            sessions: Vec::new(),
            active_idx: 0,
            expanded: false,
            height_px: init_h,
            last_cols: 110,
            last_rows: 12,
            dragging_resize: false,
            drag_start_y: 0.0,
            drag_start_height: init_h,
            sel_anchor: None,
            sel_head: None,
            selecting: false,
            selection_copied: false,
            copied_notice_until: None,
            cell_width_px: 7.2,
            screen_bounds: Rc::new(Cell::new(None)),
            wake_tx,
            _wake_task: wake_task,
            theme,
            font_size: prefs.font_size.clamp(10.0, 24.0),
            font_family: prefs.font_family.clone(),
            active_port_forwards: 0,
            connected_clusters: 0,
            available_update_version: None,
            last_error: None,
        }
    }

    fn effective_font_family(&self) -> &str {
        let trimmed = self.font_family.trim();
        if trimmed.is_empty() {
            crate::theme::MONO_FONT
        } else {
            trimmed
        }
    }

    fn row_height_px(&self) -> f32 {
        (self.font_size * 1.35).round().max(14.0)
    }

    pub fn update_font(
        &mut self,
        font_size: f32,
        font_family: String,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.font_size = font_size.clamp(10.0, 24.0);
        self.font_family = font_family;
        let (rows, cols) = self.compute_grid(window);
        if rows != self.last_rows || cols != self.last_cols {
            self.last_rows = rows;
            self.last_cols = cols;
            for s in &self.sessions {
                s.resize(rows, cols);
            }
        }
        cx.notify();
    }

    fn measure_cell_width(&mut self, window: &gpui::Window) -> f32 {
        let fam = self.effective_font_family().to_string();
        let font_id = window.text_system().resolve_font(&font(fam));
        if let Ok(sz) = window
            .text_system()
            .advance(font_id, px(self.font_size), 'M')
        {
            let w = f32::from(sz.width);
            if w > 3.0 && w < 30.0 {
                self.cell_width_px = w;
            }
        }
        self.cell_width_px
    }

    fn compute_grid(&mut self, window: &gpui::Window) -> (u16, u16) {
        let cw = self.measure_cell_width(window);
        let row_h = self.row_height_px();
        let rows = ((self.height_px - 44.0) / row_h)
            .floor()
            .max(6.0) as u16;
        let vw = f32::from(window.viewport_size().width);
        let cols = ((vw - TERM_PAD_X_PX * 2.0 - 4.0) / cw)
            .floor()
            .max(40.0) as u16;
        (rows, cols)
    }

    pub fn is_dragging_resize(&self) -> bool {
        self.dragging_resize
    }

    pub fn height_px(&self) -> f32 {
        self.height_px
    }

    pub fn is_selecting(&self) -> bool {
        self.selecting
    }

    fn clear_selection(&mut self) {
        self.sel_anchor = None;
        self.sel_head = None;
        self.selecting = false;
        self.selection_copied = false;
    }

    fn mark_copied(&mut self, cx: &mut Context<Self>) {
        self.selection_copied = true;
        self.copied_notice_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(1200));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1250))
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn normalized_selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, b) = (self.sel_anchor?, self.sel_head?);
        if a <= b { Some((a, b)) } else { Some((b, a)) }
    }

    fn pos_to_cell(&self, pos: Point<Pixels>) -> Option<(usize, usize)> {
        let bounds = self.screen_bounds.get()?;
        let session = self.sessions.get(self.active_idx)?;
        let snap = session.snapshot();
        if snap.rows == 0 || snap.cols == 0 {
            return None;
        }
        let rel_x = (f32::from(pos.x) - f32::from(bounds.origin.x) - TERM_PAD_X_PX).max(0.0);
        let rel_y = (f32::from(pos.y) - f32::from(bounds.origin.y) - TERM_PAD_Y_PX).max(0.0);
        let row = ((rel_y / self.row_height_px()).floor() as usize).min(snap.rows as usize - 1);
        let col = ((rel_x / self.cell_width_px.max(4.0)).floor() as usize).min(snap.cols as usize - 1);
        Some((row, col))
    }

    fn selected_text(&self) -> Option<String> {
        let ((r0, c0), (r1, c1)) = self.normalized_selection()?;
        let session = self.sessions.get(self.active_idx)?;
        let snap = session.snapshot();
        if r0 >= snap.lines.len() {
            return None;
        }
        let r1 = r1.min(snap.lines.len().saturating_sub(1));
        let mut out = String::new();
        for r in r0..=r1 {
            let row = &snap.lines[r];
            if row.is_empty() {
                if r < r1 {
                    out.push('\n');
                }
                continue;
            }
            let start_c = if r == r0 { c0.min(row.len() - 1) } else { 0 };
            let end_c = if r == r1 { c1.min(row.len() - 1) } else { row.len() - 1 };
            if start_c <= end_c {
                let mut line = String::new();
                for cell in &row[start_c..=end_c] {
                    line.push_str(&cell.ch);
                }
                out.push_str(line.trim_end());
            }
            if r < r1 {
                out.push('\n');
            }
        }
        if out.is_empty() { None } else { Some(out) }
    }

    fn copy_selection_or_all(&mut self, cx: &mut Context<Self>) {
        if let Some(sel) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(sel));
            self.mark_copied(cx);
            return;
        }
        if let Some(session) = self.sessions.get(self.active_idx) {
            let snap = session.snapshot();
            let mut text = String::new();
            for line in &snap.lines {
                let s: String = line.iter().map(|c| c.ch.as_str()).collect();
                text.push_str(s.trim_end());
                text.push('\n');
            }
            let trimmed = text.trim_end_matches('\n').to_string();
            if !trimmed.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(trimmed));
                self.mark_copied(cx);
            }
        }
    }

    fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.sessions.get(self.active_idx) {
            if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
                session.write_bytes(normalized.as_bytes());
                self.clear_selection();
                cx.notify();
            }
        }
    }

    pub fn handle_window_selection_move(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if self.selecting {
            if let Some(cell) = self.pos_to_cell(pos) {
                if self.sel_head != Some(cell) {
                    self.sel_head = Some(cell);
                    self.selection_copied = false;
                    cx.notify();
                }
            }
        }
    }

    pub fn end_selection(&mut self, cx: &mut Context<Self>) {
        if self.selecting {
            self.selecting = false;
            if self.sel_anchor == self.sel_head {
                self.sel_anchor = None;
                self.sel_head = None;
                self.selection_copied = false;
            }
            cx.notify();
        }
    }

    fn on_screen_mouse_down(&mut self, event: &MouseDownEvent, window: &mut gpui::Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        if let Some((row, col)) = self.pos_to_cell(event.position) {
            self.selection_copied = false;
            if event.click_count == 2 {
                // Select word under cursor
                if let Some(session) = self.sessions.get(self.active_idx) {
                    let snap = session.snapshot();
                    if let Some(line) = snap.lines.get(row) {
                        let is_word = |idx: usize| -> bool {
                            line.get(idx)
                                .and_then(|c| c.ch.chars().next())
                                .map(|ch| !ch.is_whitespace())
                                .unwrap_or(false)
                        };
                        let mut start = col;
                        while start > 0 && is_word(start - 1) {
                            start -= 1;
                        }
                        let mut end = col;
                        while end + 1 < line.len() && is_word(end + 1) {
                            end += 1;
                        }
                        self.sel_anchor = Some((row, start));
                        self.sel_head = Some((row, end));
                        self.selecting = false;
                    }
                }
            } else if event.click_count >= 3 {
                // Select whole line
                if let Some(session) = self.sessions.get(self.active_idx) {
                    let snap = session.snapshot();
                    let last_col = snap.cols.saturating_sub(1) as usize;
                    self.sel_anchor = Some((row, 0));
                    self.sel_head = Some((row, last_col));
                    self.selecting = false;
                }
            } else {
                self.sel_anchor = Some((row, col));
                self.sel_head = Some((row, col));
                self.selecting = true;
            }
            cx.notify();
        }
    }

    fn on_screen_right_down(&mut self, _event: &MouseDownEvent, window: &mut gpui::Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        if let Some(sel) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(sel));
            self.clear_selection();
            self.mark_copied(cx);
        } else {
            self.paste_clipboard(cx);
        }
    }

    pub fn handle_window_resize_move(&mut self, y_px: f32, window: &gpui::Window, cx: &mut Context<Self>) {
        if self.dragging_resize {
            let dy = self.drag_start_y - y_px;
            self.height_px = (self.drag_start_height + dy).clamp(140.0, 560.0);
            let (rows, cols) = self.compute_grid(window);
            if rows != self.last_rows || cols != self.last_cols {
                self.last_rows = rows;
                self.last_cols = cols;
                for s in &self.sessions {
                    s.resize(rows, cols);
                }
            }
            cx.notify();
        }
    }

    pub fn end_resize(&mut self) {
        self.dragging_resize = false;
    }

    pub fn open_target(
        &mut self,
        target: TerminalTarget,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let (rows, cols) = self.compute_grid(window);
        self.last_rows = rows;
        self.last_cols = cols;
        let session = match TerminalSession::spawn(target, rows, cols, self.wake_tx.clone()) {
            Ok(s) => s,
            Err(e) => {
                self.last_error = Some(format!("{e:#}"));
                self.expanded = true;
                cx.notify();
                return Err(e);
            }
        };
        self.last_error = None;
        self.clear_selection();
        self.sessions.push(Arc::new(session));
        self.active_idx = self.sessions.len() - 1;
        self.expanded = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
        Ok(())
    }

    pub fn toggle(&mut self, context: Option<String>, window: &mut gpui::Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        if self.sessions.is_empty() {
            if self.expanded && self.last_error.is_some() {
                self.expanded = false;
                self.last_error = None;
                cx.notify();
                Ok(())
            } else {
                self.open_target(TerminalTarget::LocalShell { context }, window, cx)
            }
        } else {
            self.expanded = !self.expanded;
            if self.expanded {
                window.focus(&self.focus_handle, cx);
            }
            cx.notify();
            Ok(())
        }
    }

    pub fn close_session(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.sessions.len() {
            self.clear_selection();
            self.sessions.remove(idx);
            if self.sessions.is_empty() {
                self.active_idx = 0;
                self.expanded = false;
            } else if self.active_idx >= self.sessions.len() {
                self.active_idx = self.sessions.len() - 1;
            }
            cx.notify();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(self.active_idx).cloned() else {
            return;
        };
        let ks = &event.keystroke;
        let key = ks.key.as_str();
        let key_lower = key.to_ascii_lowercase();

        // macOS Cmd+C / Cmd+V
        if ks.modifiers.platform {
            if key_lower == "v" {
                self.paste_clipboard(cx);
                cx.stop_propagation();
            } else if key_lower == "c" {
                self.copy_selection_or_all(cx);
                cx.stop_propagation();
            }
            return;
        }

        // Windows/Linux: Ctrl+Shift+C (copy), Ctrl+V / Ctrl+Shift+V (paste),
        // and smart Ctrl+C (first press copies while keeping selection visible so
        // third-party selection-capture tools sending Ctrl+C on mouse-up don't wipe
        // the highlight; a second Ctrl+C clears selection and sends SIGINT 0x03).
        #[cfg(not(target_os = "macos"))]
        if ks.modifiers.control {
            if key_lower == "v" {
                self.paste_clipboard(cx);
                cx.stop_propagation();
                return;
            }
            if key_lower == "c" {
                if ks.modifiers.shift {
                    self.copy_selection_or_all(cx);
                    cx.stop_propagation();
                    return;
                }
                if !self.selection_copied {
                    if let Some(sel) = self.selected_text() {
                        cx.write_to_clipboard(ClipboardItem::new_string(sel));
                        self.mark_copied(cx);
                        cx.stop_propagation();
                        return;
                    }
                }
            }
        }

        if key_lower == "escape" && self.sel_anchor.is_some() {
            self.clear_selection();
            cx.notify();
            cx.stop_propagation();
            return;
        }

        if self.sel_anchor.is_some() {
            self.clear_selection();
            cx.notify();
        }

        cx.stop_propagation();

        if ks.modifiers.control {
            if key.len() == 1 {
                let b = key.as_bytes()[0].to_ascii_lowercase();
                if b.is_ascii_lowercase() {
                    let ctrl_byte = b - b'a' + 1;
                    session.write_bytes(&[ctrl_byte]);
                    return;
                }
            }
            match key {
                "[" => { session.write_bytes(&[0x1b]); return; }
                "\\" => { session.write_bytes(&[0x1c]); return; }
                "]" => { session.write_bytes(&[0x1d]); return; }
                _ => {}
            }
        }

        let bytes: &[u8] = match key {
            "enter" => b"\r",
            "backspace" => &[0x7f],
            "tab" => b"\t",
            "escape" => &[0x1b],
            "up" => b"\x1b[A",
            "down" => b"\x1b[B",
            "right" => b"\x1b[C",
            "left" => b"\x1b[D",
            "home" => b"\x1b[H",
            "end" => b"\x1b[F",
            "delete" => b"\x1b[3~",
            "pageup" => b"\x1b[5~",
            "pagedown" => b"\x1b[6~",
            "space" => b" ",
            _ => {
                if let Some(ch) = &ks.key_char {
                    session.write_bytes(ch.as_bytes());
                } else if key.len() == 1 {
                    session.write_bytes(key.as_bytes());
                }
                return;
            }
        };
        session.write_bytes(bytes);
    }

    fn on_resize_down(&mut self, event: &MouseDownEvent, _window: &mut gpui::Window, _cx: &mut Context<Self>) {
        self.dragging_resize = true;
        self.drag_start_y = f32::from(event.position.y);
        self.drag_start_height = self.height_px;
    }

    fn on_resize_move(&mut self, event: &MouseMoveEvent, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.handle_window_resize_move(f32::from(event.position.y), window, cx);
    }

    fn on_resize_up(&mut self, _: &MouseUpEvent, _window: &mut gpui::Window, _cx: &mut Context<Self>) {
        self.dragging_resize = false;
    }
}

impl Focusable for TerminalDock {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalDock {
    fn render(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let show_body = self.expanded && (!self.sessions.is_empty() || self.last_error.is_some());
        if show_body {
            let (rows, cols) = self.compute_grid(window);
            if rows != self.last_rows || cols != self.last_cols {
                self.last_rows = rows;
                self.last_cols = cols;
                for s in &self.sessions {
                    s.resize(rows, cols);
                }
            }
        }
        let total_h = if show_body { self.height_px } else { 30.0 };

        let mut root = div()
            .flex()
            .flex_col()
            .w_full()
            .overflow_hidden()
            .flex_shrink_0()
            .bg(theme.bg_card)
            .border_t_1()
            .border_color(theme.border_default)
            .on_mouse_move(cx.listener(Self::on_resize_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_resize_up));

        if show_body {
            root = root.child(
                div()
                    .id("terminal-resize-handle")
                    .w_full()
                    .h(px(4.0))
                    .cursor(gpui::CursorStyle::ResizeUpDown)
                    .hover(|s| s.bg(theme.brand_500.opacity(0.6)))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_resize_down)),
            );
        }

        // Dock header / session tab bar
        let mut tab_strip = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .flex_1()
            .min_w_0()
            .overflow_hidden();

        for (i, sess) in self.sessions.iter().enumerate() {
            let is_active = show_body && i == self.active_idx;
            let title = sess.title.clone();
            tab_strip = tab_strip.child(
                div()
                    .id(("term-tab", i))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .h(px(24.0))
                    .rounded(px(4.0))
                    .bg(if is_active { theme.bg_muted } else { theme.transparent() })
                    .hover(|s| s.bg(theme.bg_hover))
                    .text_size(px(11.5))
                    .text_color(if is_active { theme.text_default } else { theme.text_subtle })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.active_idx = i;
                        this.expanded = true;
                        this.clear_selection();
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }))
                    .child(icon_svg("icons/terminal.svg", 12.0, if is_active { theme.brand_400 } else { theme.icon_muted }))
                    .child(title)
                    .child(
                        div()
                            .id(("term-close", i))
                            .p(px(2.0))
                            .rounded(px(3.0))
                            .hover(|s| s.bg(theme.bg_pressed))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_session(i, cx);
                            }))
                            .child(icon_svg("icons/x.svg", 11.0, theme.icon_muted)),
                    ),
            );
        }

        let pod_debug_target = self.sessions.get(self.active_idx).and_then(|s| match &s.target {
            TerminalTarget::PodExec {
                context,
                namespace,
                pod,
                container,
            } => Some(TerminalTarget::PodDebug {
                context: context.clone(),
                namespace: namespace.clone(),
                pod: pod.clone(),
                container: container.clone(),
            }),
            _ => None,
        });
        let has_active_session = show_body && self.sessions.get(self.active_idx).is_some();

        let show_copied = self
            .copied_notice_until
            .map(|until| std::time::Instant::now() < until)
            .unwrap_or(false);

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(30.0))
            .px(px(8.0))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_1()
                    .min_w_0()
                    .child(
                        btn_ghost("term-toggle-btn", &theme)
                            .h(px(24.0))
                            .px(px(6.0))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let _ = this.toggle(None, window, cx);
                            }))
                            .child(icon_svg("icons/terminal.svg", 14.0, theme.icon_muted))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(theme.text_subtle)
                                    .child("Terminal"),
                            ),
                    )
                    .child(tab_strip)
                    .when(show_body || !self.sessions.is_empty(), |el| {
                        el.child(
                            btn_ghost("term-new-btn", &theme)
                                .h(px(22.0))
                                .px(px(5.0))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let _ = this.open_target(TerminalTarget::LocalShell { context: None }, window, cx);
                                }))
                                .child(icon_svg("icons/plus.svg", 12.0, theme.icon_muted)),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .text_size(px(11.0))
                    .text_color(theme.text_subtle)
                    .when_some(self.available_update_version.clone(), |el, ver| {
                        el.child(
                            div()
                                .id("term-update-badge")
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .h(px(20.0))
                                .px(px(7.0))
                                .rounded(px(999.0))
                                .bg(theme.brand_subtle)
                                .border_1()
                                .border_color(theme.brand_700)
                                .text_size(px(11.0))
                                .text_color(theme.brand_400)
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.bg_selected))
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(TerminalDockEvent::OpenUpdateModal);
                                }))
                                .child(icon_svg("icons/download.svg", 11.0, theme.brand_400))
                                .child(format!("Update v{ver}")),
                        )
                    })
                    .when(self.active_port_forwards > 0, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_color(theme.success_text)
                                .child(div().size(px(6.0)).rounded_full().bg(theme.success_icon))
                                .child(format!("{} port forward{}", self.active_port_forwards, if self.active_port_forwards == 1 { "" } else { "s" })),
                        )
                    })
                    .when_some(pod_debug_target, |el, dbg_target| {
                        el.child(
                            btn_ghost("term-debug-btn", &theme)
                                .h(px(20.0))
                                .px(px(6.0))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let _ = this.open_target(dbg_target.clone(), window, cx);
                                }))
                                .child(icon_svg("icons/wrench.svg", 11.0, theme.warning_icon))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child("Debug (busybox)"),
                                ),
                        )
                    })
                    .when(has_active_session, |el| {
                        el.child(
                            btn_ghost("term-copy-btn", &theme)
                                .h(px(20.0))
                                .px(px(6.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_selection_or_all(cx);
                                }))
                                .child(icon_svg(
                                    if show_copied { "icons/check.svg" } else { "icons/copy.svg" },
                                    11.0,
                                    if show_copied { theme.success_icon } else { theme.icon_muted },
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(if show_copied { theme.success_text } else { theme.text_subtle })
                                        .child(if show_copied { "Copied" } else { "Copy" }),
                                ),
                        )
                        .child(
                            btn_ghost("term-paste-btn", &theme)
                                .h(px(20.0))
                                .px(px(6.0))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    this.paste_clipboard(cx);
                                }))
                                .child(div().text_size(px(11.0)).text_color(theme.text_subtle).child("Paste")),
                        )
                    })
                    .when(show_body, |el| {
                        el.child(
                            btn_ghost("term-collapse-btn", &theme)
                                .h(px(20.0))
                                .px(px(4.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.expanded = false;
                                    cx.notify();
                                }))
                                .child(icon_svg("icons/chevron-down.svg", 13.0, theme.icon_muted)),
                        )
                    }),
            );

        root = root.child(header);

        if show_body {
            if let Some(session) = self.sessions.get(self.active_idx) {
                let snap = session.snapshot();
                let focused = self.focus_handle.is_focused(window);
                let sel_range = self.normalized_selection();
                let bounds_cell = self.screen_bounds.clone();
                let bounds_tracker = canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0();

                let term_font_fam = SharedString::from(self.effective_font_family().to_string());
                let term_font_sz = self.font_size;
                let term_row_h = self.row_height_px();

                let mut rows_col = div()
                    .relative()
                    .w_full()
                    .min_h_full()
                    .flex()
                    .flex_col()
                    .px(px(TERM_PAD_X_PX))
                    .py(px(TERM_PAD_Y_PX))
                    .child(bounds_tracker);

                for (r_idx, row) in snap.lines.iter().enumerate() {
                    // Coalesce consecutive cells with matching style into runs for fast rendering
                    let mut row_div = div()
                        .flex()
                        .items_center()
                        .h(px(term_row_h))
                        .whitespace_nowrap();
                    let mut run_text = String::new();
                    let mut run_fg = theme.terminal_fg;
                    let mut run_bg = theme.terminal_bg;
                    let mut run_bold = false;

                    for (c_idx, cell) in row.iter().enumerate() {
                        let is_selected = sel_range
                            .map(|(start, end)| (r_idx, c_idx) >= start && (r_idx, c_idx) <= end)
                            .unwrap_or(false);
                        let is_cursor = focused
                            && r_idx == snap.cursor_row as usize
                            && c_idx == snap.cursor_col as usize;
                        let mut fg = vt100_color_to_hsla(cell.fg, false, &theme);
                        let mut bg = vt100_color_to_hsla(cell.bg, true, &theme);
                        if cell.inverse || is_cursor {
                            std::mem::swap(&mut fg, &mut bg);
                        }
                        if is_cursor {
                            bg = theme.brand_400;
                            fg = theme.bg_subtle;
                        }
                        if is_selected {
                            bg = theme.brand_600;
                            fg = theme.text_on_color;
                        }
                        if !run_text.is_empty() && (fg != run_fg || bg != run_bg || cell.bold != run_bold) {
                            let mut span = div().text_color(run_fg);
                            if run_bg != theme.terminal_bg {
                                span = span.bg(run_bg);
                            }
                            if run_bold {
                                span = span.font_weight(gpui::FontWeight::BOLD);
                            }
                            row_div = row_div.child(span.child(std::mem::take(&mut run_text)));
                        }
                        if run_text.is_empty() {
                            run_fg = fg;
                            run_bg = bg;
                            run_bold = cell.bold;
                        }
                        run_text.push_str(&cell.ch);
                    }
                    if !run_text.is_empty() {
                        let trimmed = if run_bg == theme.terminal_bg {
                            run_text.trim_end().to_string()
                        } else {
                            run_text
                        };
                        if !trimmed.is_empty() {
                            let mut span = div().text_color(run_fg);
                            if run_bg != theme.terminal_bg {
                                span = span.bg(run_bg);
                            }
                            if run_bold {
                                span = span.font_weight(gpui::FontWeight::BOLD);
                            }
                            row_div = row_div.child(span.child(trimmed));
                        }
                    }
                    rows_col = rows_col.child(row_div);
                }

                let screen_el = div()
                    .id("terminal-screen")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .bg(theme.terminal_bg)
                    .font_family(term_font_fam)
                    .text_size(px(term_font_sz))
                    .line_height(px(term_row_h))
                    .cursor(CursorStyle::IBeam)
                    .track_focus(&self.focus_handle)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_screen_mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::on_screen_right_down))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        this.handle_window_selection_move(ev.position, cx);
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.end_selection(cx);
                    }))
                    .on_key_down(cx.listener(Self::on_key_down))
                    .child(rows_col);

                root = root.child(screen_el);
            } else if let Some(ref err) = self.last_error {
                root = root.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .bg(theme.terminal_bg)
                        .p(px(12.0))
                        .gap(px(6.0))
                        .font_family(SharedString::from(self.effective_font_family().to_string()))
                        .text_size(px(self.font_size))
                        .child(
                            div()
                                .text_color(theme.danger_text)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child("Failed to start terminal session:"),
                        )
                        .child(
                            div()
                                .text_color(theme.text_muted)
                                .child(err.clone()),
                        ),
                );
            }
        }

        let spring = SpringAnimation::new(SpringConfig::new(320.0, 32.0, 1.0))
            .to(px(total_h))
            .with_epsilon(0.5)
            .playback(if self.dragging_resize {
                SpringPlayback::Completed
            } else {
                SpringPlayback::Running
            });

        root.with_spring("terminal-dock-height", spring, |el, h| el.h(h))
    }
}
