//! Shared delimiter controls and the second set editor.
use super::*;
use engine::sets::{self, Operation, Order};
use gpui_kit::{component::input::Textarea, Div};
use view::button;

pub(super) struct SetsState {
    second: Entity<TextareaState>,
    prefix: Entity<InputState>,
    suffix: Entity<InputState>,
}

impl SetsState {
    pub(super) fn refresh_placeholders(&self, w: &mut Window, cx: &mut Context<Toolbox>) {
        self.second.update(cx, |ed, cx| ed.set_placeholder(tr("粘贴集合 B，使用上方输入分隔符"), w, cx));
        self.prefix.update(cx, |ed, cx| ed.set_placeholder(tr("每项前缀"), w, cx));
        self.suffix.update(cx, |ed, cx| ed.set_placeholder(tr("每项后缀"), w, cx));
    }

    pub(super) fn new(w: &mut Window, cx: &mut Context<Toolbox>) -> Self {
        let second = cx.new(|cx| {
            TextareaState::new(w, cx)
                .rows(5)
                .soft_wrap(true)
                .placeholder(tr("粘贴集合 B，使用上方输入分隔符"))
        });
        let prefix = cx.new(|cx| InputState::new(w, cx).placeholder(tr("每项前缀")));
        let suffix = cx.new(|cx| InputState::new(w, cx).placeholder(tr("每项后缀")));
        cx.subscribe_in(&second, w, |this, _, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::Change) && this.options.tool == Tool::Sets {
                this.preview_live(w, cx);
            }
        })
        .detach();
        for input in [&prefix, &suffix] {
            cx.subscribe_in(input, w, |this, _, event: &InputEvent, w, cx| {
                if matches!(this.options.tool, Tool::Delimiter | Tool::Sets) {
                    match event {
                        InputEvent::Change => this.preview_live(w, cx),
                        InputEvent::PressEnter { .. } => this.run(w, cx),
                        _ => {}
                    }
                }
            })
            .detach();
        }
        Self {
            second,
            prefix,
            suffix,
        }
    }
}

impl Toolbox {
    pub(super) fn pack_list(&self, custom: String, cx: &App) -> String {
        let second = if self.options.tool == Tool::Sets {
            self.sets.second.read(cx).value().to_string()
        } else {
            String::new()
        };
        sets::encode(
            custom,
            &self.sets.prefix.read(cx).value().to_string(),
            &self.sets.suffix.read(cx).value().to_string(),
            &second,
        )
    }
    pub(super) fn unpack_list(
        &mut self,
        encoded: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> String {
        let (custom, prefix, suffix, b) = sets::decode(&encoded);
        self.sets
            .prefix
            .update(cx, |e, cx| e.set_value(prefix, w, cx));
        self.sets
            .suffix
            .update(cx, |e, cx| e.set_value(suffix, w, cx));
        self.sets
            .second
            .update(cx, |e, cx| e.set_value(b.to_owned(), w, cx));
        custom
    }
    pub(super) fn clear_lists(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.unpack_list(String::new(), w, cx);
    }
    pub(super) fn set_inputs(&self, first: impl IntoElement) -> Div {
        let container = v_flex().size_full().min_h_0().overflow_hidden();
        if self.options.tool != Tool::Sets {
            return container.child(first);
        }
        container
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(first),
            )
            .child(
                v_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .gap(px(6.))
                    .p(px(10.))
                    .child(tr("集合 B"))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .child(Textarea::new(&self.sets.second)),
                    ),
            )
    }
    pub(super) fn set_controls(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let list = self.options.list;
        let mut panel = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(4.))
            .px(px(12.))
            .pb(px(6.));
        let mut row = h_flex().w_full().flex_wrap().gap(px(4.));
        if self.options.tool == Tool::Sets {
            let mut operations = h_flex().w_full().flex_wrap().gap(px(4.));
            for (i, (op, label)) in [
                (Operation::Intersection, "交集"),
                (Operation::Union, "并集"),
                (Operation::LeftOnly, "A − B"),
                (Operation::RightOnly, "B − A"),
                (Operation::Symmetric, "对称差集"),
                (Operation::RepeatLeft, "A 重复项"),
                (Operation::RepeatRight, "B 重复项"),
            ]
            .into_iter()
            .enumerate()
            {
                operations = operations.child(
                    button(("set-op", i), "", tr(label), p, list.operation == op).on_click(
                        cx.listener(move |this, _, w, cx| {
                            this.options.list.operation = op;
                            this.preview_live(w, cx);
                        }),
                    ),
                );
            }
            panel = panel.child(operations);
        } else {
            row = row.child(
                button("list-dedup", "", tr("去重"), p, list.dedup).on_click(cx.listener(
                    |this, _, w, cx| {
                        this.options.list.dedup = !this.options.list.dedup;
                        this.preview_live(w, cx);
                    },
                )),
            );
        }
        row = row.child(
            button("list-trim", "", tr("修剪首尾空白"), p, !list.keep_spaces).on_click(
                cx.listener(|this, _, w, cx| {
                    this.options.list.keep_spaces = !this.options.list.keep_spaces;
                    this.preview_live(w, cx);
                }),
            ),
        );
        for (i, (order, label)) in [
            (Order::Original, "原序"),
            (Order::Ascending, "升序"),
            (Order::Descending, "降序"),
        ]
        .into_iter()
        .enumerate()
        {
            row = row.child(
                button(("list-order", i), "", tr(label), p, list.order == order).on_click(
                    cx.listener(move |this, _, w, cx| {
                        this.options.list.order = order;
                        this.preview_live(w, cx);
                    }),
                ),
            );
        }
        for field in [&self.sets.prefix, &self.sets.suffix] {
            row = row.child(
                div().w(px(110.)).child(
                    crate::ui_primitives::t3k_input(field, crate::ui_primitives::BTN_H_STANDARD)
                        .cleanable(true),
                ),
            );
        }
        panel.child(row)
    }
}
