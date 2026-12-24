use crate::theme::ThemePalette;
use crate::ui::yaml_highlight::highlight_yaml_line;
use gpui::{
    Animation, AnimationExt, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle,
    Focusable, KeyDownEvent, MouseButton, MouseDownEvent, ScrollHandle, UniformListScrollHandle,
    canvas, div, ease_out_quint, point, prelude::*, pulsating_between, px, uniform_list,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum CodeEditorEvent {
    Changed,
    Save,
    Escape,
    RequestEdit,
    PreviewChanges,
}

const MAX_UNDO_HISTORY: usize = 100;

pub struct CodeEditor {
    focus_handle: FocusHandle,
    lines: Vec<String>,
    max_line_chars: usize,
    cursor_row: usize,
    cursor_col: usize,
    undo_stack: Vec<(Vec<String>, usize, usize)>,
    redo_stack: Vec<(Vec<String>, usize, usize)>,
    vscroll: UniformListScrollHandle,
    hscroll: ScrollHandle,
    content_origin_x: Rc<Cell<f32>>,
    read_only_hint_until: Option<Instant>,
    pub read_only: bool,
    pub borderless: bool,
    pub theme: ThemePalette,
    pub font_size: f32,
}

impl EventEmitter<CodeEditorEvent> for CodeEditor {}

impl CodeEditor {
    pub fn new(initial: impl Into<String>, theme: ThemePalette, cx: &mut Context<Self>) -> Self {
        let text = initial.into();
        let lines = split_lines(&text);
        let max_line_chars = compute_max_chars(&lines);
        Self {
            focus_handle: cx.focus_handle(),
            lines,
            max_line_chars,
            cursor_row: 0,
            cursor_col: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            vscroll: UniformListScrollHandle::new(),
            hscroll: ScrollHandle::new(),
            content_origin_x: Rc::new(Cell::new(0.0)),
            read_only_hint_until: None,
            read_only: false,
            borderless: false,
            theme,
            // Exact Aptakube Monaco fontSize: base(16) - 2 = 14px, lineHeight: 1.5
            font_size: 14.0,
        }
    }

    pub fn value(&self) -> String {
        self.lines.join("\n")
    }

    pub fn set_value(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.lines = split_lines(&text.into());
        self.max_line_chars = compute_max_chars(&self.lines);
        self.cursor_row = self.cursor_row.min(self.lines.len().saturating_sub(1));
        self.cursor_col = self.cursor_col.min(self.lines[self.cursor_row].len());
        self.clamp_col();
        self.undo_stack.clear();
        self.redo_stack.clear();
        cx.notify();
    }

    fn refresh_max_chars(&mut self) {
        self.max_line_chars = compute_max_chars(&self.lines);
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.remove(0);
        }
        self.undo_stack
            .push((self.lines.clone(), self.cursor_row, self.cursor_col));
        self.redo_stack.clear();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some((lines, row, col)) = self.undo_stack.pop() {
            self.redo_stack
                .push((self.lines.clone(), self.cursor_row, self.cursor_col));
            self.lines = lines;
            self.refresh_max_chars();
            self.cursor_row = row.min(self.lines.len().saturating_sub(1));
            self.cursor_col = col.min(self.lines[self.cursor_row].len());
            self.clamp_col();
            self.emit_change(cx);
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some((lines, row, col)) = self.redo_stack.pop() {
            self.undo_stack
                .push((self.lines.clone(), self.cursor_row, self.cursor_col));
            self.lines = lines;
            self.refresh_max_chars();
            self.cursor_row = row.min(self.lines.len().saturating_sub(1));
            self.cursor_col = col.min(self.lines[self.cursor_row].len());
            self.clamp_col();
            self.emit_change(cx);
        }
    }

    fn show_read_only_hint(&mut self, cx: &mut Context<Self>) {
        let deadline = Instant::now() + Duration::from_millis(2200);
        self.read_only_hint_until = Some(deadline);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2250))
                .await;
            let _ = this.update(cx, |ed, cx| {
                if ed
                    .read_only_hint_until
                    .is_some_and(|t| Instant::now() >= t)
                {
                    ed.read_only_hint_until = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn emit_change(&mut self, cx: &mut Context<Self>) {
        self.refresh_max_chars();
        cx.emit(CodeEditorEvent::Changed);
        cx.notify();
    }

    fn clamp_col(&mut self) {
        let len = self.lines[self.cursor_row].len();
        if self.cursor_col > len {
            self.cursor_col = len;
        }
        while self.cursor_col > 0 && !self.lines[self.cursor_row].is_char_boundary(self.cursor_col)
        {
            self.cursor_col -= 1;
        }
    }

    fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.read_only {
            self.show_read_only_hint(cx);
            return;
        }
        self.push_undo();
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
        self.vscroll
            .scroll_to_item(self.cursor_row, gpui::ScrollStrategy::Nearest);
        self.emit_change(cx);
    }

    fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let key = ks.key.as_str();

        if crate::theme::is_primary_modifier(&ks.modifiers) {
            match key.to_ascii_lowercase().as_str() {
                "c" => {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.value()));
                    cx.stop_propagation();
                    return;
                }
                "v" => {
                    if self.read_only {
                        self.show_read_only_hint(cx);
                    } else if let Some(txt) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        self.insert_text(&txt, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "e" if self.read_only => {
                    self.read_only_hint_until = None;
                    cx.emit(CodeEditorEvent::RequestEdit);
                    cx.stop_propagation();
                    return;
                }
                "s" if !self.read_only => {
                    cx.emit(CodeEditorEvent::Save);
                    cx.stop_propagation();
                    return;
                }
                "p" if !self.read_only => {
                    cx.emit(CodeEditorEvent::PreviewChanges);
                    cx.stop_propagation();
                    return;
                }
                "z" if !self.read_only => {
                    if ks.modifiers.shift {
                        self.redo(cx);
                    } else {
                        self.undo(cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    self.cursor_col = 0;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    self.cursor_col = self.lines[self.cursor_row].len();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            }
        }

        if key == "escape" && !self.read_only {
            cx.emit(CodeEditorEvent::Escape);
            cx.stop_propagation();
            return;
        }

        if !self.read_only {
            cx.stop_propagation();
        }

        match key {
            "up" => {
                if self.cursor_row > 0 {
                    self.cursor_row -= 1;
                    self.clamp_col();
                    self.vscroll
                        .scroll_to_item(self.cursor_row, gpui::ScrollStrategy::Nearest);
                    cx.notify();
                }
            }
            "down" => {
                if self.cursor_row + 1 < self.lines.len() {
                    self.cursor_row += 1;
                    self.clamp_col();
                    self.vscroll
                        .scroll_to_item(self.cursor_row, gpui::ScrollStrategy::Nearest);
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
            "enter" => {
                if self.read_only {
                    self.show_read_only_hint(cx);
                    return;
                }
                let before_cursor = &self.lines[self.cursor_row][..self.cursor_col];
                let mut indent: String = before_cursor
                    .chars()
                    .take_while(|c| *c == ' ')
                    .collect();
                if before_cursor.trim_end().ends_with(':') {
                    indent.push_str("  ");
                }
                self.insert_text(&format!("\n{indent}"), cx);
            }
            "tab" => {
                if self.read_only {
                    self.show_read_only_hint(cx);
                    return;
                }
                if ks.modifiers.shift {
                    let leading_spaces = self.lines[self.cursor_row]
                        .chars()
                        .take_while(|c| *c == ' ')
                        .count()
                        .min(2);
                    if leading_spaces > 0 {
                        self.push_undo();
                        self.lines[self.cursor_row].drain(0..leading_spaces);
                        self.cursor_col = self.cursor_col.saturating_sub(leading_spaces);
                        self.emit_change(cx);
                    }
                } else {
                    self.insert_text("  ", cx);
                }
            }
            "backspace" => {
                if self.read_only {
                    self.show_read_only_hint(cx);
                    return;
                }
                if self.cursor_col > 0 {
                    self.push_undo();
                    let prev = self.lines[self.cursor_row][..self.cursor_col]
                        .char_indices()
                        .last()
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    self.lines[self.cursor_row].drain(prev..self.cursor_col);
                    self.cursor_col = prev;
                    self.emit_change(cx);
                } else if self.cursor_row > 0 {
                    self.push_undo();
                    let removed = self.lines.remove(self.cursor_row);
                    self.cursor_row -= 1;
                    self.cursor_col = self.lines[self.cursor_row].len();
                    self.lines[self.cursor_row].push_str(&removed);
                    self.emit_change(cx);
                }
            }
            "delete" => {
                if self.read_only {
                    self.show_read_only_hint(cx);
                    return;
                }
                let len = self.lines[self.cursor_row].len();
                if self.cursor_col < len {
                    self.push_undo();
                    let ch_len = self.lines[self.cursor_row][self.cursor_col..]
                        .chars()
                        .next()
                        .map(|c| c.len_utf8())
                        .unwrap_or(1);
                    self.lines[self.cursor_row].drain(self.cursor_col..self.cursor_col + ch_len);
                    self.emit_change(cx);
                } else if self.cursor_row + 1 < self.lines.len() {
                    self.push_undo();
                    let next = self.lines.remove(self.cursor_row + 1);
                    self.lines[self.cursor_row].push_str(&next);
                    self.emit_change(cx);
                }
            }
            "space" => {
                if self.read_only {
                    self.show_read_only_hint(cx);
                    return;
                }
                self.insert_text(" ", cx);
            }
            _ => {
                if !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform {
                    if let Some(ch) = &ks.key_char {
                        if self.read_only {
                            if !ch.is_empty() && !ch.chars().all(char::is_control) {
                                self.show_read_only_hint(cx);
                            }
                        } else {
                            self.insert_text(ch, cx);
                        }
                    } else if key.len() == 1 {
                        if self.read_only {
                            self.show_read_only_hint(cx);
                        } else {
                            self.insert_text(key, cx);
                        }
                    }
                }
            }
        }
    }

    fn place_cursor_from_click(&mut self, row: usize, ev: &MouseDownEvent) {
        self.cursor_row = row.min(self.lines.len().saturating_sub(1));
        let origin_x = self.content_origin_x.get();
        let char_w = (self.font_size * 0.6).max(4.0);
        let rel_x = (f32::from(ev.position.x) - origin_x).max(0.0);
        let target_chars = (rel_x / char_w).round() as usize;
        let line = &self.lines[self.cursor_row];
        let byte_idx = line
            .char_indices()
            .nth(target_chars)
            .map(|(idx, _)| idx)
            .unwrap_or(line.len());
        self.cursor_col = byte_idx;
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

fn compute_max_chars(lines: &[String]) -> usize {
    lines.iter().map(|l| l.chars().count()).max().unwrap_or(0)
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
        let row_height = (font_size * 1.5).round(); // Aptakube Monaco lineHeight: 1.5 (21px at 14px)
        let char_w = font_size * 0.6;
        let total = self.lines.len();
        // Aptakube Monaco: lineNumbersMinChars: 4 + lineDecorationsWidth: 10
        let gutter_w = if total >= 10000 {
            64.0
        } else if total >= 1000 {
            56.0
        } else {
            50.0
        };
        let gutter_gap = 12.0;

        // Aptakube Monaco background: #1d1d20 (dark) / #f6f6f7 (light) == theme.bg_card
        let editor_bg = theme.bg_card;
        let line_num_color: gpui::Hsla = if theme.is_dark {
            gpui::rgb(0x858585).into()
        } else {
            theme.text_placeholder
        };

        let show_ro_hint = self.read_only
            && self
                .read_only_hint_until
                .is_some_and(|t| Instant::now() < t);

        // Compute content width so horizontal scrolling only activates when lines exceed viewport
        let content_min_w = gutter_w + gutter_gap + (self.max_line_chars as f32 * char_w) + 48.0;
        // Include 3 trailing blank virtual rows so the floating bottom-right edit bar never obscures the last lines
        let virtual_count = total + 3;

        let mut ulist = uniform_list(
            "code-editor-ulist",
            virtual_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let mut rows = Vec::with_capacity(range.len());
                for i in range {
                    if i >= this.lines.len() {
                        rows.push(
                            div()
                                .id(("code-pad", i))
                                .h(px(row_height))
                                .w_full()
                                .into_any_element(),
                        );
                        continue;
                    }
                    let line = &this.lines[i];
                    let is_cur = focused && !this.read_only && i == this.cursor_row;
                    let row_bg = if is_cur {
                        theme.bg_hover
                    } else {
                        theme.transparent()
                    };
                    let col_byte = this.cursor_col.min(line.len());
                    let col_chars = line[..col_byte].chars().count();
                    let caret_x = col_chars as f32 * char_w;

                    let content_el = div()
                        .relative()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .child(highlight_yaml_line(line, &theme))
                        .when(is_cur, |el| {
                            el.child(
                                div()
                                    .id("code-editor-caret")
                                    .absolute()
                                    .left(px(caret_x))
                                    .top(px(2.0))
                                    .w(px(1.5))
                                    .h(px((row_height - 4.0).max(12.0)))
                                    .bg(theme.text_strong)
                                    .with_animation(
                                        "caret-blink",
                                        Animation::new(Duration::from_millis(1060))
                                            .repeat()
                                            .with_max_fps(12.0)
                                            .with_easing(pulsating_between(0.15, 1.0)),
                                        |el, alpha| el.opacity(alpha),
                                    ),
                            )
                        });

                    rows.push(
                        div()
                            .id(("code-line", i))
                            .flex()
                            .items_center()
                            .w_full()
                            .h(px(row_height))
                            .pr(px(20.0))
                            .bg(row_bg)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    this.place_cursor_from_click(i, ev);
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .w(px(gutter_w))
                                    .flex_shrink_0()
                                    .pr(px(gutter_gap))
                                    .text_right()
                                    .text_size(px(font_size))
                                    .text_color(if is_cur {
                                        theme.text_muted
                                    } else {
                                        line_num_color
                                    })
                                    .child(format!("{}", i + 1)),
                            )
                            .child(content_el)
                            .into_any_element(),
                    );
                }
                rows
            }),
        )
        .flex_1()
        .min_h_0()
        .w_full()
        .pt(px(10.0)) // Aptakube Monaco padding: { top: 10 }
        .track_scroll(&self.vscroll);
        ulist.style().restrict_scroll_to_axis = Some(true);

        let origin_tracker = self.content_origin_x.clone();
        let hs_wheel = self.hscroll.clone();

        let hscroll_container = div()
            .id("code-editor-hscroll")
            .size_full()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.hscroll)
            .on_scroll(cx.listener(move |_, ev: &gpui::ScrollEvent, window, cx| {
                if ev.modifiers.shift {
                    let delta = ev.delta.pixel_delta(window.line_height());
                    if delta.x == px(0.0) && delta.y != px(0.0) {
                        let max_ox = f32::from(hs_wheel.max_offset().x);
                        if max_ox > 0.5 {
                            let cur = f32::from(hs_wheel.offset().x);
                            let next = (cur + f32::from(delta.y)).clamp(-max_ox, 0.0);
                            hs_wheel.set_offset(point(px(next), px(0.0)));
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                }
            }))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .h_full()
                    .min_w_full()
                    .w(px(content_min_w))
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                origin_tracker
                                    .set(f32::from(bounds.origin.x) + gutter_w + gutter_gap);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(ulist),
            );

        let focus_handle = self.focus_handle.clone();
        let mut wrapper = div()
            .relative()
            .size_full()
            .bg(editor_bg)
            .font_family(crate::theme::MONO_FONT)
            .text_size(px(font_size))
            .cursor(if self.read_only {
                CursorStyle::Arrow
            } else {
                CursorStyle::IBeam
            })
            .track_focus(&self.focus_handle)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&focus_handle, cx);
            })
            .on_key_down(cx.listener(Self::on_key_down));

        if !self.borderless {
            wrapper = wrapper
                .border_1()
                .border_color(if focused && !self.read_only {
                    theme.border_focus
                } else {
                    theme.border_default
                })
                .rounded(px(6.0))
                .overflow_hidden();
        }

        wrapper.child(hscroll_container).when(show_ro_hint, |el| {
            let shortcut = if cfg!(target_os = "macos") {
                "⌘E"
            } else {
                "Ctrl+E"
            };
            el.child(
                div()
                    .id("code-ro-hint")
                    .absolute()
                    .top(px(10.0))
                    .right(px(16.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(theme.bg_default)
                    .border_1()
                    .border_color(theme.border_default)
                    .shadow_md()
                    .font_family(crate::theme::UI_FONT)
                    .text_size(px(12.5))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "Cannot edit in read-only mode. Use {shortcut} to enable editing."
                    ))
                    .with_animation(
                        "ro-hint-in",
                        Animation::new(Duration::from_millis(150)).with_easing(ease_out_quint()),
                        |el, t| el.opacity(t).mt(px((1.0 - t) * -4.0)),
                    ),
            )
        })
    }
}
