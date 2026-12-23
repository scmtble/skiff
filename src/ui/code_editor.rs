use crate::theme::ThemePalette;
use crate::ui::yaml_highlight::highlight_yaml_line;
use gpui::{
    ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, div, prelude::*, px,
};

#[derive(Debug, Clone)]
pub enum CodeEditorEvent {
    Changed(String),
}

pub struct CodeEditor {
    focus_handle: FocusHandle,
    lines: Vec<String>,
    cursor_row: usize,
    cursor_col: usize,
    pub read_only: bool,
    pub theme: ThemePalette,
    pub font_size: f32,
}

impl EventEmitter<CodeEditorEvent> for CodeEditor {}

impl CodeEditor {
    pub fn new(initial: impl Into<String>, theme: ThemePalette, cx: &mut Context<Self>) -> Self {
        let text = initial.into();
        let lines = split_lines(&text);
        Self {
            focus_handle: cx.focus_handle(),
            lines,
            cursor_row: 0,
            cursor_col: 0,
            read_only: false,
            theme,
            font_size: 12.0,
        }
    }

    pub fn value(&self) -> String {
        self.lines.join("\n")
    }

    pub fn set_value(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.lines = split_lines(&text.into());
        self.cursor_row = self.cursor_row.min(self.lines.len().saturating_sub(1));
        self.cursor_col = self.cursor_col.min(self.lines[self.cursor_row].len());
        cx.notify();
    }

    fn emit_change(&mut self, cx: &mut Context<Self>) {
        cx.emit(CodeEditorEvent::Changed(self.value()));
        cx.notify();
    }

    fn clamp_col(&mut self) {
        let len = self.lines[self.cursor_row].len();
        if self.cursor_col > len {
            self.cursor_col = len;
        }
        while !self.lines[self.cursor_row].is_char_boundary(self.cursor_col) {
            self.cursor_col -= 1;
        }
    }

    fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let parts: Vec<&str> = normalized.split('\n').collect();
        let row = self.cursor_row;
        let col = self.cursor_col;
        let current = self.lines[row].clone();
        let (before, after) = current.split_at(col);
        if parts.len() == 1 {
            self.lines[row] = format!("{before}{}{after}", parts[0]);
            self.cursor_col = col + parts[0].len();
        } else {
            self.lines[row] = format!("{before}{}", parts[0]);
            let last_idx = parts.len() - 1;
            for (i, part) in parts.iter().enumerate().skip(1) {
                let line_str = if i == last_idx {
                    format!("{part}{after}")
                } else {
                    (*part).to_string()
                };
                self.lines.insert(row + i, line_str);
            }
            self.cursor_row = row + last_idx;
            self.cursor_col = parts[last_idx].len();
        }
        self.emit_change(cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut gpui::Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let key = ks.key.as_str();

        if crate::theme::is_primary_modifier(&ks.modifiers) {
            match key.to_ascii_lowercase().as_str() {
                "c" => {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.value()));
                    cx.stop_propagation();
                    return;
                }
                "v" if !self.read_only => {
                    if let Some(txt) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        self.insert_text(&txt, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            }
        }

        if !self.read_only {
            cx.stop_propagation();
        }

        match key {
            "up" => {
                if self.cursor_row > 0 {
                    self.cursor_row -= 1;
                    self.clamp_col();
                    cx.notify();
                }
            }
            "down" => {
                if self.cursor_row + 1 < self.lines.len() {
                    self.cursor_row += 1;
                    self.clamp_col();
                    cx.notify();
                }
            }
            "left" => {
                if self.cursor_col > 0 {
                    let prev = self.lines[self.cursor_row][..self.cursor_col]
                        .char_indices()
                        .last()
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    self.cursor_col = prev;
                } else if self.cursor_row > 0 {
                    self.cursor_row -= 1;
                    self.cursor_col = self.lines[self.cursor_row].len();
                }
                cx.notify();
            }
            "right" => {
                let len = self.lines[self.cursor_row].len();
                if self.cursor_col < len {
                    let ch_len = self.lines[self.cursor_row][self.cursor_col..]
                        .chars()
                        .next()
                        .map(|c| c.len_utf8())
                        .unwrap_or(1);
                    self.cursor_col += ch_len;
                } else if self.cursor_row + 1 < self.lines.len() {
                    self.cursor_row += 1;
                    self.cursor_col = 0;
                }
                cx.notify();
            }
            "home" => {
                self.cursor_col = 0;
                cx.notify();
            }
            "end" => {
                self.cursor_col = self.lines[self.cursor_row].len();
                cx.notify();
            }
            "enter" if !self.read_only => {
                // preserve current line indentation
                let indent: String = self.lines[self.cursor_row]
                    .chars()
                    .take_while(|c| *c == ' ')
                    .collect();
                self.insert_text(&format!("\n{indent}"), cx);
            }
            "tab" if !self.read_only => {
                self.insert_text("  ", cx);
            }
            "backspace" if !self.read_only => {
                if self.cursor_col > 0 {
                    let prev = self.lines[self.cursor_row][..self.cursor_col]
                        .char_indices()
                        .last()
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    self.lines[self.cursor_row].drain(prev..self.cursor_col);
                    self.cursor_col = prev;
                    self.emit_change(cx);
                } else if self.cursor_row > 0 {
                    let removed = self.lines.remove(self.cursor_row);
                    self.cursor_row -= 1;
                    self.cursor_col = self.lines[self.cursor_row].len();
                    self.lines[self.cursor_row].push_str(&removed);
                    self.emit_change(cx);
                }
            }
            "space" if !self.read_only => {
                self.insert_text(" ", cx);
            }
            _ => {
                if !self.read_only && !ks.modifiers.control && !ks.modifiers.alt {
                    if let Some(ch) = &ks.key_char {
                        self.insert_text(ch, cx);
                    } else if key.len() == 1 {
                        self.insert_text(key, cx);
                    }
                }
            }
        }
    }
}

fn split_lines(s: &str) -> Vec<String> {
    let lines: Vec<String> = s.lines().map(String::from).collect();
    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    }
}

impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CodeEditor {
    fn render(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let theme = self.theme;
        let font_size = self.font_size;
        let row_height = font_size * 1.55;
        let total = self.lines.len();
        let gutter_w = if total >= 1000 { 46.0 } else if total >= 100 { 38.0 } else { 30.0 };

        let focus_handle = self.focus_handle.clone();
        let mut container = div()
            .id("code-editor-scroll")
            .size_full()
            .overflow_y_scroll()
            .bg(if theme.is_dark { theme.bg_subtle } else { theme.bg_card })
            .border_1()
            .border_color(if focused { theme.border_focus } else { theme.border_default })
            .rounded(px(6.0))
            .py(px(6.0))
            .font_family(crate::theme::MONO_FONT)
            .text_size(px(font_size))
            .cursor(if self.read_only { CursorStyle::Arrow } else { CursorStyle::IBeam })
            .track_focus(&self.focus_handle)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&focus_handle, cx);
            })
            .on_key_down(cx.listener(Self::on_key_down));

        for (i, line) in self.lines.iter().enumerate() {
            let is_cur = focused && !self.read_only && i == self.cursor_row;
            let row_bg = if is_cur { theme.bg_hover } else { theme.transparent() };
            let col = self.cursor_col.min(line.len());

            let content_el = if is_cur {
                let before = line[..col].to_string();
                let after = line[col..].to_string();
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .whitespace_nowrap()
                    .text_color(theme.text_default)
                    .child(before)
                    .child(div().w(px(1.5)).h(px(font_size + 2.0)).bg(theme.brand_400))
                    .child(after)
            } else {
                div()
                    .flex_1()
                    .whitespace_nowrap()
                    .child(highlight_yaml_line(line, &theme))
            };

            container = container.child(
                div()
                    .id(("code-line", i))
                    .flex()
                    .items_center()
                    .h(px(row_height))
                    .px(px(8.0))
                    .bg(row_bg)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.cursor_row = i;
                        this.cursor_col = this.lines[i].len();
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(gutter_w))
                            .flex_shrink_0()
                            .pr(px(10.0))
                            .text_right()
                            .text_size(px(font_size - 1.0))
                            .text_color(theme.text_placeholder)
                            .child(format!("{}", i + 1)),
                    )
                    .child(content_el),
            );
        }

        container
    }
}
