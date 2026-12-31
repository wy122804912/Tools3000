//! Dedicated Diff tool view and pending clipboard diff payload ingestion.
use super::*;
use crate::i18n::t;
use crate::typography::fpx;
use engine::diff::{self, DiffKind, DiffResult, DiffRow};
use gpui_kit::{
    component::input::{InputEvent, Textarea, TextareaState},
    uniform_list, Div, UniformListScrollHandle,
};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct PendingDiffPayload {
    pub left_label: String,
    pub right_label: String,
    pub left: String,
    pub right: String,
    pub created_at_ms: i64,
}

impl Default for PendingDiffPayload {
    fn default() -> Self {
        Self {
            left_label: String::new(),
            right_label: String::new(),
            left: String::new(),
            right: String::new(),
            created_at_ms: 0,
        }
    }
}

pub(super) fn read_and_consume_pending_diff(root: &Path) -> Option<PendingDiffPayload> {
    let path = root.join("dev_toolbox_pending_diff.json");
    if !path.is_file() {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    let _ = fs::remove_file(&path);
    serde_json::from_slice::<PendingDiffPayload>(&bytes).ok()
}

pub(super) struct DiffState {
    pub left_input: Entity<TextareaState>,
    pub right_input: Entity<TextareaState>,
    pub left_label: String,
    pub right_label: String,
    pub side_by_side: bool,
    pub ignore_json_key_order: bool,
    pub show_inputs: bool,
    pub result: Option<Arc<DiffResult>>,
    pub computing: bool,
    pub generation: u64,
    pub scroll: UniformListScrollHandle,
    pub task: Option<gpui_kit::Task<()>>,
}

impl DiffState {
    pub(super) fn refresh_placeholders(&self, w: &mut Window, cx: &mut Context<Toolbox>) {
        self.left_input.update(cx, |ed, cx| ed.set_placeholder(t("devToolboxDiff.leftPlaceholder"), w, cx));
        self.right_input.update(cx, |ed, cx| ed.set_placeholder(t("devToolboxDiff.rightPlaceholder"), w, cx));
    }

    pub fn new(w: &mut Window, cx: &mut Context<Toolbox>) -> Self {
        let left_input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder(t("devToolboxDiff.leftPlaceholder"))
                .rows(6)
                .soft_wrap(false)
        });
        let right_input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder(t("devToolboxDiff.rightPlaceholder"))
                .rows(6)
                .soft_wrap(false)
        });
        cx.subscribe_in(&left_input, w, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) && this.options.tool == Tool::Diff {
                this.schedule_diff_compute(cx);
            }
        })
        .detach();
        cx.subscribe_in(&right_input, w, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) && this.options.tool == Tool::Diff {
                this.schedule_diff_compute(cx);
            }
        })
        .detach();
        Self {
            left_input,
            right_input,
            left_label: String::new(),
            right_label: String::new(),
            side_by_side: true,
            ignore_json_key_order: true,
            show_inputs: true,
            result: None,
            computing: false,
            generation: 0,
            scroll: UniformListScrollHandle::default(),
            task: None,
        }
    }
}

impl Toolbox {
    pub(super) fn apply_pending_diff(
        &mut self,
        payload: PendingDiffPayload,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.options.tool = Tool::Diff;
        self.show_history = false;
        self.diff.left_label = payload.left_label;
        self.diff.right_label = payload.right_label;
        self.diff.show_inputs = false;
        self.diff
            .left_input
            .update(cx, |ed, cx| ed.set_value(&payload.left, w, cx));
        self.diff
            .right_input
            .update(cx, |ed, cx| ed.set_value(&payload.right, w, cx));
        self.schedule_diff_compute(cx);
        cx.notify();
    }

    pub(super) fn schedule_diff_compute(&mut self, cx: &mut Context<Self>) {
        let left = self.diff.left_input.read(cx).value().to_string();
        let right = self.diff.right_input.read(cx).value().to_string();
        let ignore_json = self.diff.ignore_json_key_order;
        self.diff.generation = self.diff.generation.wrapping_add(1);
        let generation = self.diff.generation;
        if left.is_empty() && right.is_empty() {
            self.diff.task = None;
            self.diff.computing = false;
            self.diff.result = None;
            cx.notify();
            return;
        }
        self.diff.computing = true;
        self.diff.task = Some(cx.spawn(async move |this, cx| {
            let computed = cx
                .background_executor()
                .spawn(async move { Arc::new(diff::compute_diff(&left, &right, ignore_json)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.diff.generation != generation {
                    return;
                }
                this.diff.computing = false;
                this.diff.result = Some(computed);
                this.diff
                    .scroll
                    .scroll_to_item(0, gpui_kit::ScrollStrategy::Top);
                cx.notify();
            });
        }));
    }

    pub(super) fn diff_toolbar(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let json_avail = self
            .diff
            .result
            .as_ref()
            .is_some_and(|r| r.json_mode_available);
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(5.))
            .py(px(10.))
            .flex_shrink_0();
        row = row
            .child(
                view::button(
                    "diff-side",
                    "columns-2",
                    t("devToolboxDiff.sideBySide"),
                    p,
                    self.diff.side_by_side,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.diff.side_by_side = true;
                    cx.notify();
                })),
            )
            .child(
                view::button(
                    "diff-inline",
                    "rows-3",
                    t("devToolboxDiff.inline"),
                    p,
                    !self.diff.side_by_side,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.diff.side_by_side = false;
                    cx.notify();
                })),
            )
            .child(
                view::button(
                    "diff-inputs",
                    "pencil",
                    t("devToolboxDiff.editInputs"),
                    p,
                    self.diff.show_inputs,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.diff.show_inputs = !this.diff.show_inputs;
                    cx.notify();
                })),
            )
            .child(
                view::button("diff-swap", "repeat", tr("交换"), p, false).on_click(cx.listener(
                    |this, _, w, cx| {
                        let l = this.diff.left_input.read(cx).value().to_string();
                        let r = this.diff.right_input.read(cx).value().to_string();
                        std::mem::swap(&mut this.diff.left_label, &mut this.diff.right_label);
                        this.diff
                            .left_input
                            .update(cx, |ed, cx| ed.set_value(&r, w, cx));
                        this.diff
                            .right_input
                            .update(cx, |ed, cx| ed.set_value(&l, w, cx));
                        this.schedule_diff_compute(cx);
                    },
                )),
            )
            .child(
                view::button("diff-clear", "trash-2", tr("清空"), p, false).on_click(cx.listener(
                    |this, _, w, cx| {
                        this.diff.left_label.clear();
                        this.diff.right_label.clear();
                        this.diff.show_inputs = true;
                        this.diff
                            .left_input
                            .update(cx, |ed, cx| ed.set_value("", w, cx));
                        this.diff
                            .right_input
                            .update(cx, |ed, cx| ed.set_value("", w, cx));
                        this.schedule_diff_compute(cx);
                    },
                )),
            );
        if json_avail {
            row = row.child(
                view::button(
                    "diff-json-norm",
                    "braces",
                    t("devToolboxDiff.jsonSortKeys"),
                    p,
                    self.diff.ignore_json_key_order,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.diff.ignore_json_key_order = !this.diff.ignore_json_key_order;
                    this.schedule_diff_compute(cx);
                })),
            );
        }
        row = row.child(div().flex_1());
        if let Some(res) = &self.diff.result {
            row = row.child(
                h_flex()
                    .gap(px(8.))
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .child(
                        div()
                            .text_color(p.success)
                            .child(format!("+{}", res.added)),
                    )
                    .child(
                        div()
                            .text_color(p.danger)
                            .child(format!("-{}", res.removed)),
                    )
                    .child(
                        div()
                            .text_color(p.accent_text)
                            .child(format!("~{}", res.modified)),
                    ),
            );
            if res.degraded {
                row = row.child(
                    div()
                        .text_size(fpx(crate::typography::TYPE_CAPTION))
                        .text_color(p.text_muted)
                        .child(t("devToolboxDiff.fastMode")),
                );
            }
        }
        row
    }

    pub(super) fn diff_body(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let mut container = v_flex().w_full().flex_1().min_h_0().gap(px(8.)).pb(px(10.));

        if self.diff.show_inputs {
            let left_title = if self.diff.left_label.is_empty() {
                t("devToolboxDiff.leftLabel")
            } else {
                SharedString::from(self.diff.left_label.clone())
            };
            let right_title = if self.diff.right_label.is_empty() {
                t("devToolboxDiff.rightLabel")
            } else {
                SharedString::from(self.diff.right_label.clone())
            };
            container = container.child(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(left_title),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(150.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(p.border_subtle)
                                    .bg(p.surface_bg)
                                    .overflow_hidden()
                                    .child(Textarea::new(&self.diff.left_input)),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(right_title),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(150.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(p.border_subtle)
                                    .bg(p.surface_bg)
                                    .overflow_hidden()
                                    .child(Textarea::new(&self.diff.right_input)),
                            ),
                    ),
            );
        }

        let mut panel = div()
            .w_full()
            .flex_1()
            .min_h_0()
            .rounded(px(9.))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_bg)
            .overflow_hidden();

        if self.diff.computing {
            panel = panel.child(
                div()
                    .size_full()
                    .p(px(16.))
                    .text_color(p.text_muted)
                    .child(tr("处理中…")),
            );
        } else if let Some(res) = self.diff.result.clone() {
            if res.rows.is_empty() {
                panel = panel.child(
                    div()
                        .size_full()
                        .p(px(16.))
                        .text_color(p.text_muted)
                        .child(t("devToolboxDiff.noDiff")),
                );
            } else {
                let side_by_side = self.diff.side_by_side;
                let row_count = res.rows.len();
                panel = panel.child(
                    uniform_list(
                        "diff-rows",
                        row_count,
                        cx.processor(move |_this, range: std::ops::Range<usize>, _, _cx| {
                            range
                                .filter_map(|ix| {
                                    let row = res.rows.get(ix)?;
                                    Some(if side_by_side {
                                        render_side_by_side_row(row, p)
                                    } else {
                                        render_inline_row(row, p)
                                    })
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.diff.scroll),
                );
            }
        } else {
            panel = panel.child(
                div()
                    .size_full()
                    .p(px(16.))
                    .text_color(p.text_muted)
                    .child(t("devToolboxDiff.emptyHint")),
            );
        }
        container.child(panel)
    }
}

fn diff_row_bg(kind: DiffKind, is_left: bool, p: GpuiPalette) -> gpui_kit::Hsla {
    match kind {
        DiffKind::Equal => gpui_kit::transparent_black(),
        DiffKind::Added => {
            if is_left {
                p.surface_hover
            } else {
                p.success.opacity(0.14)
            }
        }
        DiffKind::Removed => {
            if is_left {
                p.danger.opacity(0.14)
            } else {
                p.surface_hover
            }
        }
        DiffKind::Modified => {
            if is_left {
                p.danger.opacity(0.11)
            } else {
                p.success.opacity(0.11)
            }
        }
    }
}

fn render_side_by_side_row(row: &DiffRow, p: GpuiPalette) -> Div {
    let l_no = row.left_line.map(|n| n.to_string()).unwrap_or_default();
    let r_no = row.right_line.map(|n| n.to_string()).unwrap_or_default();
    h_flex()
        .w_full()
        .h(px(22.))
        .text_size(fpx(crate::typography::TYPE_CAPTION))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .px(px(6.))
                .gap(px(8.))
                .bg(diff_row_bg(row.kind, true, p))
                .border_r_1()
                .border_color(p.border_subtle)
                .child(
                    div()
                        .w(px(34.))
                        .flex_shrink_0()
                        .text_color(p.text_muted)
                        .child(l_no),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(p.text_primary)
                        .child(row.left_text.clone()),
                ),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .px(px(6.))
                .gap(px(8.))
                .bg(diff_row_bg(row.kind, false, p))
                .child(
                    div()
                        .w(px(34.))
                        .flex_shrink_0()
                        .text_color(p.text_muted)
                        .child(r_no),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(p.text_primary)
                        .child(row.right_text.clone()),
                ),
        )
}

fn render_inline_row(row: &DiffRow, p: GpuiPalette) -> Div {
    let (prefix, bg, text) = match row.kind {
        DiffKind::Equal => (" ", gpui_kit::transparent_black(), row.left_text.as_str()),
        DiffKind::Added => ("+", p.success.opacity(0.14), row.right_text.as_str()),
        DiffKind::Removed => ("-", p.danger.opacity(0.14), row.left_text.as_str()),
        DiffKind::Modified => ("~", p.accent_soft, row.right_text.as_str()),
    };
    let line_label = match (row.left_line, row.right_line) {
        (Some(l), Some(r)) if l == r => format!("{l}"),
        (Some(l), Some(r)) => format!("{l}→{r}"),
        (Some(l), None) => format!("{l}"),
        (None, Some(r)) => format!("{r}"),
        (None, None) => String::new(),
    };
    h_flex()
        .w_full()
        .h(px(22.))
        .px(px(6.))
        .gap(px(8.))
        .bg(bg)
        .text_size(fpx(crate::typography::TYPE_CAPTION))
        .child(
            div()
                .w(px(54.))
                .flex_shrink_0()
                .text_color(p.text_muted)
                .child(line_label),
        )
        .child(
            div()
                .w(px(14.))
                .flex_shrink_0()
                .text_color(match row.kind {
                    DiffKind::Added => p.success,
                    DiffKind::Removed => p.danger,
                    DiffKind::Modified => p.accent_text,
                    DiffKind::Equal => p.text_muted,
                })
                .child(prefix),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(p.text_primary)
                .child(if row.kind == DiffKind::Modified {
                    format!("{}  =>  {}", row.left_text, row.right_text)
                } else {
                    text.to_string()
                }),
        )
}
