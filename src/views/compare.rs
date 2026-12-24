use crate::k8s::actions::fetch_single_resource;
use crate::k8s::contexts::ClusterPool;
use crate::k8s::runtime;
use crate::theme::ThemePalette;
use crate::ui::components::{
    btn_ghost, btn_outline, context_pill, icon_svg, no_window_drag, window_header_bar,
};
use crate::views::types::CompareTarget;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use gpui::{Context, UniformListScrollHandle, div, prelude::*, px, uniform_list};
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffKind {
    Equal,
    Removed,
    Added,
    Changed,
    Separator(usize),
}

#[derive(Debug, Clone)]
struct SideBySideRow {
    left_no: Option<usize>,
    left_text: String,
    right_no: Option<usize>,
    right_text: String,
    kind: DiffKind,
}

pub enum CompareAction {
    OpenDetail(CompareTarget),
    PrefsChanged(crate::preferences::ComparePrefs),
}

pub struct CompareView {
    pub left: CompareTarget,
    pub right: CompareTarget,
    pool: ClusterPool,
    loading: bool,
    left_raw: Option<Value>,
    right_raw: Option<Value>,
    left_err: Option<String>,
    right_err: Option<String>,
    include_metadata_status: bool,
    only_differences: bool,
    decode_secrets: bool,
    rows: Arc<Vec<SideBySideRow>>,
    diff_count: usize,
    scroll: UniformListScrollHandle,
    _task: Option<gpui::Task<()>>,
}

impl CompareView {
    pub fn new(
        pool: ClusterPool,
        left: CompareTarget,
        right: CompareTarget,
        prefs: crate::preferences::ComparePrefs,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            left,
            right,
            pool,
            loading: true,
            left_raw: None,
            right_raw: None,
            left_err: None,
            right_err: None,
            include_metadata_status: prefs.include_metadata_status,
            only_differences: prefs.only_differences,
            decode_secrets: false,
            rows: Arc::new(Vec::new()),
            diff_count: 0,
            scroll: UniformListScrollHandle::new(),
            _task: None,
        };
        view.refresh(cx);
        view
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();

        let pool = self.pool.clone();
        let l = self.left.clone();
        let r = self.right.clone();
        let (tx, rx) = async_channel::bounded(1);

        runtime::spawn(async move {
            let lr = fetch_single_resource(&pool, &l.context, &l.spec, l.namespace.as_deref(), &l.name).await;
            let rr = fetch_single_resource(&pool, &r.context, &r.spec, r.namespace.as_deref(), &r.name).await;
            let _ = tx.send((lr, rr)).await;
        });

        self._task = Some(cx.spawn(async move |this, cx| {
            if let Ok((lr, rr)) = rx.recv().await {
                let _ = this.update(cx, |this, cx| {
                    match lr {
                        Ok(v) => {
                            this.left_raw = Some(v);
                            this.left_err = None;
                        }
                        Err(e) => {
                            this.left_raw = None;
                            this.left_err = Some(e.to_string());
                        }
                    }
                    match rr {
                        Ok(v) => {
                            this.right_raw = Some(v);
                            this.right_err = None;
                        }
                        Err(e) => {
                            this.right_raw = None;
                            this.right_err = Some(e.to_string());
                        }
                    }
                    this.loading = false;
                    this.recompute_diff();
                    cx.notify();
                });
            }
        }));
    }

    fn recompute_diff(&mut self) {
        let left_yaml = self
            .left_raw
            .as_ref()
            .map(|v| normalize_to_yaml(v, self.include_metadata_status, self.decode_secrets))
            .unwrap_or_default();
        let right_yaml = self
            .right_raw
            .as_ref()
            .map(|v| normalize_to_yaml(v, self.include_metadata_status, self.decode_secrets))
            .unwrap_or_default();

        let left_lines: Vec<&str> = left_yaml.lines().collect();
        let right_lines: Vec<&str> = right_yaml.lines().collect();
        let all_rows = compute_side_by_side_diff(&left_lines, &right_lines);
        self.diff_count = all_rows
            .iter()
            .filter(|r| matches!(r.kind, DiffKind::Added | DiffKind::Removed | DiffKind::Changed))
            .count();

        let final_rows = if self.only_differences {
            collapse_unchanged(all_rows, 2)
        } else {
            all_rows
        };
        self.rows = Arc::new(final_rows);
    }

    pub fn render_view(
        &mut self,
        theme: &ThemePalette,
        on_action: impl Fn(CompareAction, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let both_secrets = self.left.spec.kind == "Secret" && self.right.spec.kind == "Secret";
        let oa_left = on_action.clone();
        let oa_right = on_action.clone();
        let oa_meta = on_action.clone();
        let oa_diff = on_action;
        let left_t = self.left.clone();
        let right_t = self.right.clone();

        let header = window_header_bar(
            div()
                .flex()
                .flex_col()
                .border_b_1()
                .border_color(theme.border_default)
                .bg(theme.bg_default)
                .flex_shrink_0(),
        )
            .child(
                div()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .child(
                        no_window_drag(
                            div()
                                .id("cmp-left-hdr")
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .px(px(14.0))
                                .py(px(10.0))
                                .border_r_1()
                                .border_color(theme.border_subtle)
                                .hover(|s| s.bg(theme.bg_hover))
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, w, cx| {
                                    oa_left(CompareAction::OpenDetail(left_t.clone()), w, cx);
                                })),
                        )
                            .child(context_pill(&self.left.context, None, theme))
                            .when_some(self.left.namespace.clone(), |el, ns| {
                                el.child(div().text_size(px(11.5)).text_color(theme.text_subtle).child(format!("{ns}/")))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text_strong)
                                    .child(self.left.name.clone()),
                            ),
                    )
                    .child(
                        no_window_drag(
                            div()
                                .id("cmp-right-hdr")
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .px(px(14.0))
                                .py(px(10.0))
                                .hover(|s| s.bg(theme.bg_hover))
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, w, cx| {
                                    oa_right(CompareAction::OpenDetail(right_t.clone()), w, cx);
                                })),
                        )
                            .child(context_pill(&self.right.context, None, theme))
                            .when_some(self.right.namespace.clone(), |el, ns| {
                                el.child(div().text_size(px(11.5)).text_color(theme.text_subtle).child(format!("{ns}/")))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text_strong)
                                    .child(self.right.name.clone()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(8.0))
                    .child(
                        no_window_drag(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(14.0)),
                        )
                            .child(checkbox_toggle(
                                "cmp-meta-toggle",
                                "Include Metadata and Status",
                                self.include_metadata_status,
                                theme,
                                cx.listener(move |this, _, w, cx| {
                                    this.include_metadata_status = !this.include_metadata_status;
                                    this.recompute_diff();
                                    oa_meta(
                                        CompareAction::PrefsChanged(crate::preferences::ComparePrefs {
                                            include_metadata_status: this.include_metadata_status,
                                            only_differences: this.only_differences,
                                        }),
                                        w,
                                        cx,
                                    );
                                    cx.notify();
                                }),
                            ))
                            .child(checkbox_toggle(
                                "cmp-only-diff",
                                "Only Differences",
                                self.only_differences,
                                theme,
                                cx.listener(move |this, _, w, cx| {
                                    this.only_differences = !this.only_differences;
                                    this.recompute_diff();
                                    oa_diff(
                                        CompareAction::PrefsChanged(crate::preferences::ComparePrefs {
                                            include_metadata_status: this.include_metadata_status,
                                            only_differences: this.only_differences,
                                        }),
                                        w,
                                        cx,
                                    );
                                    cx.notify();
                                }),
                            ))
                            .when(both_secrets, |el| {
                                el.child(
                                    btn_outline(
                                        "cmp-decode-sec",
                                        if self.decode_secrets { "Encode All" } else { "Decode All" },
                                        theme,
                                    )
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .text_size(px(12.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.decode_secrets = !this.decode_secrets;
                                        this.recompute_diff();
                                        cx.notify();
                                    })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_subtle)
                                    .child(if self.loading {
                                        "Loading…".to_string()
                                    } else if self.diff_count == 0 {
                                        "Identical".to_string()
                                    } else {
                                        format!("{} changed lines", self.diff_count)
                                    }),
                            )
                            .child(
                                btn_ghost("cmp-swap", theme)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        std::mem::swap(&mut this.left, &mut this.right);
                                        std::mem::swap(&mut this.left_raw, &mut this.right_raw);
                                        std::mem::swap(&mut this.left_err, &mut this.right_err);
                                        this.recompute_diff();
                                        cx.notify();
                                    }))
                                    .child(icon_svg("icons/git-compare.svg", 13.0, theme.icon_muted))
                                    .child("Swap"),
                            )
                            .child(
                                btn_ghost("cmp-refresh", theme)
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                                    .child(icon_svg("icons/refresh.svg", 13.0, theme.icon_muted)),
                            ),
                    ),
            );

        let body = if let Some(err) = self.left_err.as_ref().or(self.right_err.as_ref()) {
            div()
                .flex_1()
                .p(px(20.0))
                .text_size(px(12.5))
                .text_color(theme.danger_text)
                .child(format!("Failed to load resource for comparison: {err}"))
                .into_any_element()
        } else if self.loading {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .text_color(theme.text_subtle)
                .child("Loading resources…")
                .into_any_element()
        } else if self.rows.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(theme.text_subtle)
                .child("No differences found.")
                .into_any_element()
        } else {
            let rows = self.rows.clone();
            let count = rows.len();
            let t = *theme;
            uniform_list("compare-diff-list", count, move |range, _window, _cx| {
                let mut out = Vec::with_capacity(range.len());
                for idx in range {
                    let row = &rows[idx];
                    if let DiffKind::Separator(n) = row.kind {
                        out.push(
                            div()
                                .h(px(22.0))
                                .w_full()
                                .px(px(12.0))
                                .bg(t.bg_muted)
                                .border_y_1()
                                .border_color(t.border_subtle)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.0))
                                .text_color(t.text_subtle)
                                .child(format!("··· {n} unchanged lines ···")),
                        );
                        continue;
                    }
                    let (l_bg, r_bg, l_fg, r_fg) = match row.kind {
                        DiffKind::Equal => (t.bg_default, t.bg_default, t.text_muted, t.text_muted),
                        DiffKind::Removed => (t.danger_bg_subtle, t.bg_subtle, t.danger_text, t.text_disabled),
                        DiffKind::Added => (t.bg_subtle, t.success_bg_subtle, t.text_disabled, t.success_text),
                        DiffKind::Changed => (t.danger_bg_subtle, t.success_bg_subtle, t.danger_text, t.success_text),
                        DiffKind::Separator(_) => unreachable!(),
                    };
                    let line_num_col: gpui::Hsla = if t.is_dark {
                        gpui::rgb(0x858585).into()
                    } else {
                        t.text_placeholder
                    };
                    let l_cell = if row.kind == DiffKind::Equal {
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(crate::ui::yaml_highlight::highlight_yaml_line(&row.left_text, &t))
                    } else {
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(l_fg)
                            .child(row.left_text.clone())
                    };
                    let r_cell = if row.kind == DiffKind::Equal {
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(crate::ui::yaml_highlight::highlight_yaml_line(&row.right_text, &t))
                    } else {
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(r_fg)
                            .child(row.right_text.clone())
                    };
                    out.push(
                        div()
                            .h(px(21.0))
                            .w_full()
                            .flex()
                            .items_center()
                            .bg(t.bg_card)
                            .font_family(crate::theme::MONO_FONT)
                            .text_size(px(14.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .bg(l_bg)
                                    .border_r_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .w(px(48.0))
                                            .pr(px(10.0))
                                            .text_right()
                                            .text_size(px(12.5))
                                            .text_color(line_num_col)
                                            .flex_shrink_0()
                                            .child(row.left_no.map(|n| n.to_string()).unwrap_or_default()),
                                    )
                                    .child(l_cell),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .bg(r_bg)
                                    .child(
                                        div()
                                            .w(px(48.0))
                                            .pr(px(10.0))
                                            .text_right()
                                            .text_size(px(12.5))
                                            .text_color(line_num_col)
                                            .flex_shrink_0()
                                            .child(row.right_no.map(|n| n.to_string()).unwrap_or_default()),
                                    )
                                    .child(r_cell),
                            ),
                    );
                }
                out
            })
            .flex_1()
            .min_h_0()
            .bg(theme.bg_card)
            .track_scroll(&self.scroll)
            .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.bg_default)
            .child(header)
            .child(body)
    }
}

fn checkbox_toggle(
    id: &'static str,
    label: &'static str,
    checked: bool,
    theme: &ThemePalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .on_click(on_click)
        .child(
            div()
                .size(px(14.0))
                .rounded(px(3.5))
                .border_1()
                .border_color(if checked { theme.brand_500 } else { theme.border_strong })
                .bg(if checked { theme.brand_600 } else { theme.transparent() })
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |e| e.child(icon_svg("icons/check.svg", 9.5, theme.text_on_color))),
        )
        .child(div().text_size(px(12.0)).text_color(theme.text_default).child(label))
}

/// Normalize JSON object identically to Aptakube's `CompareView::normalize`.
pub fn normalize_to_yaml(raw: &Value, include_metadata_status: bool, decode_secrets: bool) -> String {
    let mut obj = raw.clone();
    if let Some(map) = obj.as_object_mut() {
        if !include_metadata_status {
            map.remove("metadata");
            map.remove("status");
        } else if let Some(meta) = map.get_mut("metadata").and_then(|v| v.as_object_mut()) {
            meta.remove("managedFields");
        }
        if decode_secrets && map.get("kind").and_then(|v| v.as_str()) == Some("Secret") {
            if let Some(data_map) = map.remove("data").and_then(|v| v.as_object().cloned()) {
                let mut decoded = serde_json::Map::new();
                for (k, v) in data_map {
                    let val = v
                        .as_str()
                        .and_then(|s| BASE64.decode(s.trim()).ok())
                        .and_then(|b| String::from_utf8(b).ok())
                        .map(Value::String)
                        .unwrap_or(v);
                    decoded.insert(k, val);
                }
                map.insert("stringData".to_string(), Value::Object(decoded));
            }
        }
    }
    serde_yaml::to_string(&obj).unwrap_or_default()
}

fn compute_side_by_side_diff(left: &[&str], right: &[&str]) -> Vec<SideBySideRow> {
    let m = left.len();
    let n = right.len();
    // Guard against pathological huge YAML files (> 2500 lines): simple positional fallback
    if m.saturating_mul(n) > 4_000_000 {
        let max_len = m.max(n);
        let mut out = Vec::with_capacity(max_len);
        for i in 0..max_len {
            let l = left.get(i).copied();
            let r = right.get(i).copied();
            let kind = match (l, r) {
                (Some(a), Some(b)) if a == b => DiffKind::Equal,
                (Some(_), Some(_)) => DiffKind::Changed,
                (Some(_), None) => DiffKind::Removed,
                (None, Some(_)) => DiffKind::Added,
                (None, None) => DiffKind::Equal,
            };
            out.push(SideBySideRow {
                left_no: l.map(|_| i + 1),
                left_text: l.unwrap_or("").to_string(),
                right_no: r.map(|_| i + 1),
                right_text: r.unwrap_or("").to_string(),
                kind,
            });
        }
        return out;
    }

    let mut dp = vec![0u32; (m + 1) * (n + 1)];
    let cols = n + 1;
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i * cols + j] = if left[i] == right[j] {
                dp[(i + 1) * cols + (j + 1)] + 1
            } else {
                dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
            };
        }
    }

    enum Op {
        Eq(usize, usize),
        Rem(usize),
        Add(usize),
    }
    let mut ops = Vec::with_capacity(m + n);
    let (mut i, mut j) = (0, 0);
    while i < m && j < n {
        if left[i] == right[j] {
            ops.push(Op::Eq(i, j));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
            ops.push(Op::Rem(i));
            i += 1;
        } else {
            ops.push(Op::Add(j));
            j += 1;
        }
    }
    while i < m {
        ops.push(Op::Rem(i));
        i += 1;
    }
    while j < n {
        ops.push(Op::Add(j));
        j += 1;
    }

    // Pair consecutive Rem + Add blocks side-by-side
    let mut rows = Vec::new();
    let mut k = 0;
    while k < ops.len() {
        match ops[k] {
            Op::Eq(li, ri) => {
                rows.push(SideBySideRow {
                    left_no: Some(li + 1),
                    left_text: left[li].to_string(),
                    right_no: Some(ri + 1),
                    right_text: right[ri].to_string(),
                    kind: DiffKind::Equal,
                });
                k += 1;
            }
            Op::Rem(_) | Op::Add(_) => {
                let mut rems = Vec::new();
                let mut adds = Vec::new();
                while k < ops.len() {
                    match ops[k] {
                        Op::Rem(li) => {
                            rems.push(li);
                            k += 1;
                        }
                        Op::Add(ri) => {
                            adds.push(ri);
                            k += 1;
                        }
                        Op::Eq(_, _) => break,
                    }
                }
                let pairs = rems.len().max(adds.len());
                for p in 0..pairs {
                    let l = rems.get(p).copied();
                    let r = adds.get(p).copied();
                    let kind = match (l, r) {
                        (Some(_), Some(_)) => DiffKind::Changed,
                        (Some(_), None) => DiffKind::Removed,
                        (None, Some(_)) => DiffKind::Added,
                        (None, None) => DiffKind::Equal,
                    };
                    rows.push(SideBySideRow {
                        left_no: l.map(|idx| idx + 1),
                        left_text: l.map(|idx| left[idx].to_string()).unwrap_or_default(),
                        right_no: r.map(|idx| idx + 1),
                        right_text: r.map(|idx| right[idx].to_string()).unwrap_or_default(),
                        kind,
                    });
                }
            }
        }
    }
    rows
}

fn collapse_unchanged(rows: Vec<SideBySideRow>, context: usize) -> Vec<SideBySideRow> {
    let n = rows.len();
    let mut keep = vec![false; n];
    for (i, r) in rows.iter().enumerate() {
        if r.kind != DiffKind::Equal {
            let start = i.saturating_sub(context);
            let end = (i + context + 1).min(n);
            for slot in &mut keep[start..end] {
                *slot = true;
            }
        }
    }
    let mut out = Vec::new();
    let mut skipped = 0usize;
    for (i, r) in rows.into_iter().enumerate() {
        if keep[i] {
            if skipped > 0 {
                out.push(SideBySideRow {
                    left_no: None,
                    left_text: String::new(),
                    right_no: None,
                    right_text: String::new(),
                    kind: DiffKind::Separator(skipped),
                });
                skipped = 0;
            }
            out.push(r);
        } else {
            skipped += 1;
        }
    }
    if skipped > 0 && !out.is_empty() {
        out.push(SideBySideRow {
            left_no: None,
            left_text: String::new(),
            right_no: None,
            right_text: String::new(),
            kind: DiffKind::Separator(skipped),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_side_by_side_diff_and_collapse() {
        let l = vec!["a: 1", "b: 2", "c: 3", "d: 4", "e: 5", "f: 6"];
        let r = vec!["a: 1", "b: 2", "c: 99", "d: 4", "e: 5", "f: 6"];
        let rows = compute_side_by_side_diff(&l, &r);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[2].kind, DiffKind::Changed);
        let collapsed = collapse_unchanged(rows, 1);
        assert!(collapsed.iter().any(|r| matches!(r.kind, DiffKind::Separator(_))));
    }
}
