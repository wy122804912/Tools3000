use super::*;
use crate::typography::{fpx, TYPE_DISPLAY, TYPE_SUBHEAD, WEIGHT_STRONG};
use gpui_kit::{
    component::input::{Input, Textarea},
    prelude::FluentBuilder as _,
};

fn metrics(value: engine::Statistics) -> [(SharedString, String); 4] {
    [
        (tr("字符数"), value.characters.to_string()),
        (tr("单词数"), value.words.to_string()),
        (
            crate::i18n::t_str("devToolboxWindow.lineCount").into(),
            value.lines.to_string(),
        ),
        (tr("字节大小"), format!("{} {}", value.bytes, tr("字节"))),
    ]
}

pub(super) fn report(value: engine::Statistics) -> String {
    metrics(value)
        .into_iter()
        .map(|(label, n)| format!("{label}\t{n}"))
        .collect::<Vec<_>>()
        .join("\n")
}

impl Toolbox {
    pub(super) fn preview_live(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reset_result();
        let version = self.generation;
        // 快速输入只处理最后一次变化。预览不写历史，也不会重置输入框的选区。
        self.live_task = Some(cx.spawn_in(w, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(90))
                .await;
            let _ = this.update_in(cx, |this, w, cx| {
                if this.generation != version
                    || !(this.options.live() || this.options.list_tool())
                {
                    return;
                }
                let text = this.input(cx);
                if !text.is_empty() || this.options.tool == Tool::Sets {
                    this.submit(Source::Preview(text), w, cx);
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn live_view(&self, p: GpuiPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let math = self.options.tool == Tool::Calculator;
        let title = if math {
            "数学计算器"
        } else {
            "文本统计"
        };
        let heading = div()
            .text_size(fpx(TYPE_DISPLAY))
            .font_weight(WEIGHT_STRONG)
            .child(tr(title));
        let caption = if math {
            format!(
                "sqrt(9)   ·   cos(0)   ·   sin(π / 2)   ·   abs(-5)   ·   {}",
                tr("三角函数使用弧度")
            )
        } else {
            tr("输入或粘贴文本，实时查看统计结果").to_string()
        };
        let mut card = v_flex()
            .w_full()
            .gap(px(18.))
            .rounded(px(12.))
            .bg(p.paper_bg)
            .border_1()
            .border_color(p.border_subtle)
            .p(px(20.))
            .flex_shrink_0();
        if math {
            card = card.child(
                v_flex()
                    .gap(px(8.))
                    .child(tr("数学表达式"))
                    .child(crate::ui_primitives::t3k_input(&self.expression, crate::ui_primitives::BTN_H_STANDARD).cleanable(true)),
            );
            let mut result = v_flex()
                .w_full()
                .gap(px(10.))
                .p(px(16.))
                .bg(p.wash)
                .rounded(px(8.))
                .child(div().text_color(p.text_secondary).child(tr("结果")));
            if let Some(error) = &self.fail {
                result = result.child(div().text_color(p.danger).child(format!(
                    "{}  ·  {} {}",
                    errors::localize(&error.message),
                    tr("列"),
                    error.column
                )));
            } else if let Some(doc) = &self.output {
                result = result.child(
                    div()
                        .w_full()
                        .h(px(32.))
                        .text_size(fpx(TYPE_DISPLAY))
                        .font_weight(WEIGHT_STRONG)
                        .child(self.result_view(doc, p, cx)),
                );
            } else {
                result = result.child(
                    div()
                        .text_size(fpx(TYPE_DISPLAY))
                        .text_color(p.text_muted)
                        .child("—"),
                );
            }
            card = card.child(result);
        } else {
            let mut stats = h_flex().w_full().gap(px(14.)).flex_wrap();
            for (label, value) in metrics(self.media.statistics) {
                stats = stats.child(
                    v_flex()
                        .flex_1()
                        .min_w(px(116.))
                        .gap(px(6.))
                        .child(div().text_color(p.text_secondary).child(label))
                        .child(
                            div()
                                .text_size(fpx(TYPE_DISPLAY))
                                .font_weight(WEIGHT_STRONG)
                                .child(value),
                        ),
                );
            }
            card = card.child(Textarea::new(&self.stats_text)).child(stats);
            if let Some(error) = &self.fail {
                card = card.child(
                    div()
                        .text_color(p.danger)
                        .child(errors::localize(&error.message)),
                );
            }
        }
        let status = if !self.note.is_empty() {
            self.note.clone()
        } else if !self.config.limits[1].enabled {
            tr("已关闭历史").to_string()
        } else if self.paused[1] {
            tr("已暂停记录").to_string()
        } else if math {
            tr("实时预览，按 Enter 保存到历史").to_string()
        } else {
            "UTF-8".into()
        };
        let footer = h_flex()
            .gap(px(8.))
            .w_full()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_color(p.text_muted)
                    .child(status),
            )
            .when(self.output.is_some(), |r| {
                r.child(
                    super::view::button("copy-live", "copy", tr("复制结果"), p, true)
                        .on_click(cx.listener(|this, _, _, cx| this.copy(false, cx))),
                )
            });
        v_flex()
            .id("live-tool")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .items_center()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(790.))
                    .px(px(8.))
                    .py(px(24.))
                    .flex_shrink_0()
                    .gap(px(12.))
                    .child(heading)
                    .child(
                        div()
                            .text_size(fpx(TYPE_SUBHEAD))
                            .text_color(p.text_secondary)
                            .child(caption),
                    )
                    .child(card.mt(px(10.)))
                    .child(footer),
            )
    }
}
