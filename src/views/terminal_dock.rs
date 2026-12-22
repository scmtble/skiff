use crate::k8s::terminal::{TerminalSession, TerminalTarget};
use crate::theme::ThemePalette;
use crate::ui::ansi::vt100_color_to_hsla;
use crate::ui::components::{btn_ghost, icon_svg};
use async_channel::Receiver;
use gpui::{
    ClipboardItem, Context, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, div, prelude::*, px,
};
use std::sync::Arc;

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
    wake_tx: async_channel::Sender<()>,
    _wake_task: gpui::Task<()>,
    pub theme: ThemePalette,
    pub active_port_forwards: usize,
    pub connected_clusters: usize,
}

impl TerminalDock {
    pub fn new(theme: ThemePalette, cx: &mut Context<Self>) -> Self {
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

        Self {
            focus_handle: cx.focus_handle(),
            sessions: Vec::new(),
            active_idx: 0,
            expanded: false,
            height_px: 208.0,
            last_cols: 110,
            last_rows: 12,
            dragging_resize: false,
            drag_start_y: 0.0,
            drag_start_height: 208.0,
            wake_tx,
            _wake_task: wake_task,
            theme,
            active_port_forwards: 0,
            connected_clusters: 0,
        }
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    fn compute_grid(&self, window: &gpui::Window) -> (u16, u16) {
        let rows = ((self.height_px - 44.0) / 16.0).floor().max(6.0) as u16;
        let vw = f32::from(window.viewport_size().width);
        let cols = ((vw - 24.0) / 7.3).floor().max(40.0) as u16;
        (rows, cols)
    }

    pub fn is_dragging_resize(&self) -> bool {
        self.dragging_resize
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
        let session = TerminalSession::spawn(target, rows, cols, self.wake_tx.clone())?;
        self.sessions.push(Arc::new(session));
        self.active_idx = self.sessions.len() - 1;
        self.expanded = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
        Ok(())
    }

    pub fn toggle(&mut self, context: Option<String>, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if self.sessions.is_empty() {
            let _ = self.open_target(TerminalTarget::LocalShell { context }, window, cx);
        } else {
            self.expanded = !self.expanded;
            if self.expanded {
                window.focus(&self.focus_handle, cx);
            }
            cx.notify();
        }
    }

    pub fn close_session(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.sessions.len() {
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
        let Some(session) = self.sessions.get(self.active_idx) else {
            return;
        };
        let ks = &event.keystroke;
        let key = ks.key.as_str();

        if ks.modifiers.platform {
            if key == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    session.write_bytes(text.as_bytes());
                }
                cx.stop_propagation();
            } else if key == "c" {
                let snap = session.snapshot();
                let mut text = String::new();
                for line in &snap.lines {
                    let s: String = line.iter().map(|c| c.ch.as_str()).collect();
                    text.push_str(s.trim_end());
                    text.push('\n');
                }
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                cx.stop_propagation();
            }
            return;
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
        let show_body = self.expanded && !self.sessions.is_empty();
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
        let total_h = if show_body { self.height_px } else { 28.0 };

        let mut root = div()
            .flex()
            .flex_col()
            .w_full()
            .h(px(total_h))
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

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(28.0))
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
                            .h(px(22.0))
                            .px(px(6.0))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle(None, window, cx);
                            }))
                            .child(icon_svg("icons/terminal.svg", 13.0, theme.icon_muted))
                            .child(
                                div()
                                    .text_size(px(12.0))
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
                let focus_handle = self.focus_handle.clone();
                let mut screen_el = div()
                    .id("terminal-screen")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .bg(theme.terminal_bg)
                    .px(px(10.0))
                    .py(px(6.0))
                    .font_family("Menlo")
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .track_focus(&self.focus_handle)
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.focus(&focus_handle, cx);
                    })
                    .on_key_down(cx.listener(Self::on_key_down));

                for (r_idx, row) in snap.lines.iter().enumerate() {
                    // Coalesce consecutive cells with matching style into runs for fast rendering
                    let mut row_div = div().flex().items_center().h(px(16.0)).whitespace_nowrap();
                    let mut run_text = String::new();
                    let mut run_fg = theme.terminal_fg;
                    let mut run_bg = theme.terminal_bg;
                    let mut run_bold = false;

                    for (c_idx, cell) in row.iter().enumerate() {
                        let is_cursor = focused && r_idx == snap.cursor_row as usize && c_idx == snap.cursor_col as usize;
                        let mut fg = vt100_color_to_hsla(cell.fg, false, &theme);
                        let mut bg = vt100_color_to_hsla(cell.bg, true, &theme);
                        if cell.inverse || is_cursor {
                            std::mem::swap(&mut fg, &mut bg);
                        }
                        if is_cursor {
                            bg = theme.brand_400;
                            fg = theme.bg_subtle;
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
                    screen_el = screen_el.child(row_div);
                }

                root = root.child(screen_el);
            }
        }

        root
    }
}
