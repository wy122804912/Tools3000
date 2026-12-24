use super::*;
use crate::typography::fpx;
use crate::assets_icons::lucide_svg;
use crate::i18n::t;
use engine::{JoinWith, SplitBy};
use gpui_kit::{component::tooltip::Tooltip, Focusable as _};
use gpui_kit::{
    component::{
        h_resizable,
        input::{Editor, Input},
        resizable_panel, TitleBar,
    },
    prelude::FluentBuilder as _,
    Div, ExternalPaths, KeyDownEvent, ObjectFit, Stateful, StyledImage as _,
};

pub(super) fn button(
    id: impl Into<gpui_kit::ElementId>,
    icon: &str,
    label: impl Into<SharedString>,
    p: GpuiPalette,
    active: bool,
) -> Stateful<Div> {
    let label = label.into();
    let id = id.into();
    let primary = id == gpui_kit::ElementId::from("go");
    h_flex()
        .id(id)
        .h(px(30.))
        .px(px(9.))
        .gap(px(6.))
        .rounded(px(6.))
        .flex_shrink_0()
        .cursor_pointer()
        .text_size(fpx(crate::typography::TYPE_BODY))
        .whitespace_nowrap()
        .bg(if active {
            p.accent_soft
        } else {
            gpui_kit::transparent_black()
        })
        .text_color(if active {
            p.accent_text
        } else {
            p.text_secondary
        })
        .hover(move |s| {
            s.bg(if primary {
                p.accent_hover
            } else if active {
                p.wash_strong
            } else {
                p.surface_hover
            })
        })
        .when(!icon.is_empty(), |el| {
            el.child(lucide_svg(icon, 15.).text_color(if primary {
                p.on_accent
            } else if active {
                p.accent_text
            } else {
                p.text_secondary
            }))
        })
        .when(!label.is_empty(), |el| el.child(label))
}
fn name(tool: Tool) -> SharedString {
    tr(match tool {
        Tool::Json => "JSON 格式化",
        Tool::Diff => return t("devToolboxDiff.name"),
        Tool::Curl => return t("devToolboxCurl.name"),
        Tool::Cron => return t("devToolboxBackend.cron"),
        Tool::Regex => return t("devToolboxBackend.regex"),
        Tool::BackendConvert => return t("devToolboxBackend.backendConvert"),
        Tool::Hosts => return t("devToolboxBackend.hosts"),
        Tool::Env => return t("devToolboxBackend.env"),
        Tool::Calculator => "数学计算器",
        Tool::Statistics => "文本统计",
        Tool::Delimiter => "分隔转换",
        Tool::Sets => "数据集合运算",
        Tool::Table => "数据表格",
        Tool::Text => "文本编码",
        Tool::Time => "Unix 时间戳",
        Tool::Image => "Base64 图片",
        Tool::Token => "Token 解析",
        Tool::Password => "密码生成器",
        Tool::Qr => "二维码",
    })
}
fn encoding(kind: Encoding) -> SharedString {
    match kind {
        Encoding::Plain => tr("原始文本"),
        Encoding::Hex => tr("UTF-8 十六进制"),
        Encoding::Url => tr("URL 编码"),
        Encoding::Base64 => "Base64".into(),
        Encoding::Unicode => "Unicode".into(),
    }
}
fn join_name(mode: JoinWith) -> SharedString {
    match mode {
        JoinWith::SqlIn => "SQL IN".into(),
        JoinWith::Pipe => format!("{} |", tr("竖线")).into(),
        JoinWith::Comma => format!("{} ,", tr("逗号")).into(),
        JoinWith::Lines => tr("换行"),
        JoinWith::Tab => "Tab".into(),
        JoinWith::Custom => tr("自定义"),
    }
}
fn size_label(bytes: usize) -> String {
    if bytes >= 1048576 {
        format!("{:.2} MiB", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}
fn now(utc: bool) -> String {
    let value = chrono::Utc::now();
    let fmt = "%Y-%m-%d %H:%M:%S %:z";
    if utc {
        value.format(fmt).to_string()
    } else {
        value.with_timezone(&chrono::Local).format(fmt).to_string()
    }
}
impl Toolbox {
    fn sidebar(&self, p: GpuiPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut side = v_flex()
            .id("dev-sidebar")
            .overflow_y_scroll()
            .w(px(160.))
            .h_full()
            .flex_shrink_0()
            .p(px(10.))
            .gap(px(5.))
            .bg(p.sidebar_bg);
        let mut encoding_heading = false;
        let mut system_heading = false;
        for (ix, &(tool, _, icon)) in runtime::TOOLS.iter().enumerate() {
            if !self.config.allows(tool) {
                continue;
            }
            if !encoding_heading && matches!(tool, Tool::Text | Tool::Time | Tool::Image | Tool::Qr | Tool::Token | Tool::Password) {
                encoding_heading = true;
                side = side.child(
                    div()
                        .mt(px(16.))
                        .mb(px(3.))
                        .px(px(9.))
                        .text_size(fpx(crate::typography::TYPE_CAPTION))
                        .text_color(p.text_muted)
                        .child(tr("编码转换")),
                );
            }
            if !system_heading && matches!(tool, Tool::Hosts | Tool::Env) {
                system_heading = true;
                side = side.child(
                    div()
                        .mt(px(16.))
                        .mb(px(3.))
                        .px(px(9.))
                        .text_size(fpx(crate::typography::TYPE_CAPTION))
                        .text_color(p.text_muted)
                        .child(t("devToolboxBackend.envSection")),
                );
            }
            side = side.child(
                button(("tool", ix), icon, name(tool), p, self.options.tool == tool)
                    .w_full()
                    .h(px(34.))
                    .overflow_hidden()
                    .gap(px(9.))
                    .on_click(cx.listener(move |this, _, w, cx| this.switch(tool, w, cx))),
            );
        }
        side.child(div().flex_1())
            .child(
                button(
                    "auto-detect-clip",
                    "sparkles",
                    t("devToolboxBackend.autoDetectClip"),
                    p,
                    self.options.auto_detect_clipboard,
                )
                .h(px(28.))
                .text_size(fpx(crate::typography::TYPE_CAPTION))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.options.auto_detect_clipboard = !this.options.auto_detect_clipboard;
                    this.remember();
                    cx.notify();
                })),
            )
            .child(
            button("settings", "settings", tr("设置"), p, false).on_click(cx.listener(
                |this, _, _, cx| {
                    if !runtime::settings(this.pid) {
                        this.note = tr("打开设置中心").to_string();
                        cx.notify()
                    }
                },
            )),
        )
    }

    fn toolbar(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let opts = self.options;
        let json = opts.tool == Tool::Json;
        let picture = matches!(opts.tool, Tool::Image | Tool::Qr);
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(5.))
            .py(px(10.))
            .flex_shrink_0();
        let sending = self.pending_http.is_some();
        let caption = if sending {
            t("devToolboxCurl.cancel")
        } else if opts.tool == Tool::Curl {
            t("devToolboxCurl.send")
        } else if json {
            tr("格式化")
        } else if opts.image_input() {
            tr("打开文件")
        } else if opts.tool == Tool::Qr {
            tr("生成二维码")
        } else if opts.tool == Tool::Password {
            tr("生成密码")
        } else if opts.tool == Tool::Calculator {
            tr("计算")
        } else if opts.tool == Tool::Statistics {
            tr("保存到历史")
        } else if opts.tool == Tool::Token {
            tr("解析")
        } else {
            tr("转换")
        };
        if opts.tool != Tool::Statistics || self.limits().enabled {
            row = row.child(
                button(
                    "go",
                    if sending {
                        "x"
                    } else if opts.image_input() {
                        "folder-open"
                    } else {
                        "play"
                    },
                    caption,
                    p,
                    false,
                )
                .bg(p.accent)
                .text_color(p.on_accent)
                .on_click(cx.listener(move |this, _, w, cx| {
                    if sending {
                        this.reset_result();
                        cx.notify();
                        return;
                    }
                    this.options.pretty = true;
                    if this.options.image_input() {
                        this.pick(w, cx)
                    } else {
                        this.run(w, cx)
                    }
                })),
            );
        }
        if json {
            row = row
                .child(
                    button("minify", "minimize-2", tr("压缩"), p, false).on_click(cx.listener(
                        |this, _, w, cx| {
                            this.options.pretty = false;
                            this.run(w, cx)
                        },
                    )),
                )
                .child(
                    button("open", "folder-open", tr("打开文件"), p, false)
                        .on_click(cx.listener(|this, _, w, cx| this.pick(w, cx))),
                );
        }
        if opts.tool == Tool::Curl {
            row = row.child(
                button("paste-curl", "clipboard-list", tr("粘贴"), p, false).on_click(cx.listener(
                    |this, _, w, cx| {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                            this.submit(Source::Paste(text), w, cx);
                        }
                    },
                )),
            );
        }
        if picture {
            row = row.child(
                button("paste", "clipboard-list", tr("粘贴图片"), p, false).on_click(cx.listener(
                    |this, _, w, cx| {
                        if let Some(item) = cx.read_from_clipboard() {
                            this.paste(&item, w, cx);
                        }
                    },
                )),
            );
        }
        if opts.tool == Tool::Text {
            row = row.child(
                button("swap", "repeat", tr("交换"), p, false).on_click(cx.listener(
                    |this, _, w, cx| {
                        let input = this.input(cx);
                        let output = this
                            .output
                            .as_ref()
                            .map(|o| o.text.as_ref().clone())
                            .unwrap_or_default();
                        std::mem::swap(&mut this.options.from, &mut this.options.to);
                        this.submit(Source::Swap(output, input), w, cx);
                    },
                )),
            );
        }
        row = row.child(
            button("clear", "trash-2", tr("清空"), p, false)
                .on_click(cx.listener(|this, _, w, cx| this.clear(w, cx))),
        );
        if json {
            row = row.child(div().mx(px(6.)).text_color(p.text_muted).child(tr("缩进")));
            for (ix, n) in [2, 4, 0].into_iter().enumerate() {
                let label = if n == 0 {
                    "Tab".to_owned()
                } else {
                    format!("{n} {}", tr("空格"))
                };
                row = row.child(
                    button(("indent", ix), "", label, p, opts.indent == n).on_click(cx.listener(
                        move |this, _, w, cx| {
                            this.options.indent = n;
                            this.options.pretty = true;
                            this.remember();
                            if this.output.is_some() {
                                this.run(w, cx)
                            }
                            cx.notify()
                        },
                    )),
                );
            }
        }
        if opts.tool == Tool::Password {
            return row;
        }
        row.child(div().flex_1()).child(
            button("history", "history", tr("历史记录"), p, self.show_history).on_click(
                cx.listener(|this, _, w, cx| {
                    this.show_history = !this.show_history;
                    this.editing = None;
                    this.history_error = None;
                    this.confirm = false;
                    if this.show_history {
                        this.refresh(w, cx)
                    }
                    cx.notify();
                }),
            ),
        )
    }

    fn parameters(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let opts = self.options;
        let mut row = h_flex()
            .flex_wrap()
            .gap(px(6.))
            .mb(px(10.))
            .text_color(p.text_secondary)
            .flex_shrink_0();
        match opts.tool {
            Tool::Text => {
                for source in [true, false] {
                    let label = if source {
                        tr("来源格式")
                    } else {
                        tr("目标格式")
                    };
                    let id = if source { "from" } else { "to" };
                    let value = if source { opts.from } else { opts.to };
                    if !source {
                        row = row.child(
                            lucide_svg("arrow-right", 16.)
                                .text_color(p.text_muted)
                                .mx(px(7.)),
                        )
                    }
                    row = row.child(label).child(
                        button(id, "", encoding(value), p, self.menu == Some(source))
                            .border_1()
                            .border_color(p.border_subtle)
                            .child(lucide_svg("chevron-down", 13.).text_color(p.text_secondary))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.menu = if this.menu == Some(source) {
                                    None
                                } else {
                                    Some(source)
                                };
                                cx.notify()
                            })),
                    );
                }
                if let Some(source) = self.menu {
                    let mut choices = h_flex()
                        .w_full()
                        .gap(px(4.))
                        .flex_wrap()
                        .bg(p.surface_bg)
                        .rounded(px(6.))
                        .p(px(4.));
                    for (ix, kind) in [
                        Encoding::Plain,
                        Encoding::Unicode,
                        Encoding::Hex,
                        Encoding::Url,
                        Encoding::Base64,
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        choices = choices.child(
                            button(
                                ("enc", ix),
                                "",
                                encoding(kind),
                                p,
                                kind == if source { opts.from } else { opts.to },
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if source {
                                        this.options.from = kind
                                    } else {
                                        this.options.to = kind
                                    }
                                    this.menu = None;
                                    this.reset_result();
                                    cx.notify()
                                },
                            )),
                        );
                    }
                    row = row.child(choices);
                }
            }
            Tool::Time => {
                for (ix, (unit, label)) in [
                    (Unit::Auto, "自动"),
                    (Unit::Seconds, "秒"),
                    (Unit::Millis, "毫秒"),
                ]
                .into_iter()
                .enumerate()
                {
                    row = row.child(
                        button(("time", ix), "", tr(label), p, opts.time_unit == unit).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.options.time_unit = unit;
                                this.reset_result();
                                cx.notify()
                            }),
                        ),
                    );
                }
                for utc in [false, true] {
                    row = row.child(
                        button(
                            ("zone", usize::from(utc)),
                            "",
                            if utc {
                                "UTC".into()
                            } else {
                                tr("本地时间")
                            },
                            p,
                            opts.utc == utc,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.options.utc = utc;
                            this.reset_result();
                            cx.notify()
                        })),
                    );
                }
                row = row
                    .child(
                        div()
                            .ml(px(6.))
                            .child(format!("{}  {}", tr("当前时间"), now(opts.utc))),
                    )
                    .child(
                        button("fill", "corner-down-left", tr("填入"), p, false).on_click(
                            cx.listener(|this, _, w, cx| {
                                this.clear(w, cx);
                                this.editor.update(cx, |ed, cx| {
                                    ed.set_value(now(this.options.utc), w, cx)
                                });
                            }),
                        ),
                    );
            }
            Tool::Image => {
                for encode in [true, false] {
                    row = row.child(
                        button(
                            ("image", usize::from(encode)),
                            "",
                            if encode {
                                tr("图片转 Base64")
                            } else {
                                tr("Base64 转图片")
                            },
                            p,
                            opts.image_encode == encode,
                        )
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if this.options.image_encode == encode {
                                return;
                            }
                            this.options.image_encode = encode;
                            if let Some(doc) = &this.output {
                                if encode {
                                    this.submit(
                                        Source::Run(String::new(), this.media.image_bytes.clone()),
                                        w,
                                        cx,
                                    )
                                } else {
                                    this.submit(Source::Paste(doc.text.as_ref().clone()), w, cx)
                                }
                            } else {
                                this.clear(w, cx)
                            }
                        })),
                    );
                }
            }
            Tool::Qr => {
                for (generate, label) in [(true, "生成二维码"), (false, "解析二维码")] {
                    row = row.child(
                        button(
                            ("qr-mode", usize::from(generate)),
                            "",
                            tr(label),
                            p,
                            opts.qr_generate == generate,
                        )
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if this.options.qr_generate != generate {
                                this.options.qr_generate = generate;
                                this.clear(w, cx);
                                this.remember();
                            }
                        })),
                    );
                }
            }
            Tool::Delimiter | Tool::Sets => {
                let mut sources = h_flex()
                    .w_full()
                    .gap(px(4.))
                    .flex_wrap()
                    .child(div().mr(px(6.)).child(tr("输入分隔符")));
                for (i, (kind, label)) in [
                    (SplitBy::Auto, "自动识别"),
                    (SplitBy::Lines, "换行"),
                    (SplitBy::Tab, "制表符"),
                    (SplitBy::Space, "空格"),
                    (SplitBy::Comma, "逗号"),
                    (SplitBy::Pipe, "竖线"),
                ]
                .into_iter()
                .enumerate()
                {
                    sources = sources.child(
                        button(("split", i), "", tr(label), p, opts.split_by == kind)
                            .when(kind == SplitBy::Auto, |el| {
                                el.tooltip(|w, cx| {
                                    Tooltip::new(tr("自动识别换行、Tab 和空格")).build(w, cx)
                                })
                            })
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.options.split_by = kind;
                                this.preview_live(w, cx);
                            })),
                    );
                }
                let mut targets = h_flex()
                    .w_full()
                    .gap(px(4.))
                    .flex_wrap()
                    .child(div().mr(px(6.)).child(tr("输出分隔符")));
                for (i, kind) in [
                    JoinWith::SqlIn,
                    JoinWith::Pipe,
                    JoinWith::Comma,
                    JoinWith::Lines,
                    JoinWith::Tab,
                    JoinWith::Custom,
                ]
                .into_iter()
                .enumerate()
                {
                    targets = targets.child(
                        button(("join", i), "", join_name(kind), p, opts.join_with == kind)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.options.join_with = kind;
                                if kind == JoinWith::Custom {
                                    this.custom_delimiter
                                        .update(cx, |field, cx| field.focus(w, cx));
                                } else if this
                                    .custom_delimiter
                                    .read(cx)
                                    .focus_handle(cx)
                                    .is_focused(w)
                                {
                                    this.focus_input(w, cx);
                                }
                                this.preview_live(w, cx);
                            })),
                    );
                }
                if opts.join_with == JoinWith::Custom {
                    targets = targets.child(
                        div()
                            .w(px(152.))
                            .child(crate::ui_primitives::t3k_input(&self.custom_delimiter, crate::ui_primitives::BTN_H_STANDARD).cleanable(true)),
                    );
                }
                row = row.child(sources).child(targets);
            }
            Tool::Curl => {
                let hint = if !self.config.limits[1].enabled {
                    tr("已关闭历史")
                } else if self.paused[self.pause_index()] {
                    tr("已暂停记录")
                } else {
                    t("devToolboxCurl.plainHistory")
                };
                row = row
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .child(lucide_svg("circle-alert", 15.).text_color(p.text_muted))
                    .child(hint);
            }
            Tool::Token => {
                let history = if !self.config.limits[1].enabled {
                    "已关闭历史"
                } else if self.paused[1] {
                    "已暂停记录"
                } else {
                    "Token 会明文保存到编码历史"
                };
                row = row
                    .child(lucide_svg("circle-alert", 15.).text_color(p.text_muted))
                    .child(tr("仅解码，未验证签名"))
                    .child(" · ")
                    .child(tr(history));
            }
            Tool::Password
            | Tool::Json
            | Tool::Calculator
            | Tool::Statistics
            | Tool::Table
            | Tool::Diff
            | Tool::Cron
            | Tool::Regex
            | Tool::BackendConvert
            | Tool::Hosts
            | Tool::Env => {}
        }
        row
    }

    fn toggle_find(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.searching = !self.searching;
        if self.searching {
            self.search.update(cx, |s, cx| s.focus(w, cx));
            self.find(false, cx);
        } else {
            self.hit = 0..0;
            self.focus_input(w, cx);
        }
        cx.notify();
    }

    fn password_form(&self, p: GpuiPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut fields = v_flex()
            .id("password-fields")
            .size_full()
            .overflow_y_scroll()
            .p(px(18.))
            .gap(px(13.))
            .text_color(p.text_secondary);
        for (label, field, hint) in [
            ("密码长度", &self.length, "1 – 256"),
            ("生成数量", &self.count, "1 – 1000"),
        ] {
            fields = fields.child(
                v_flex()
                    .gap(px(5.))
                    .w_full()
                    .child(
                        h_flex().flex_wrap().gap(px(8.)).child(tr(label)).child(
                            div()
                                .text_color(p.text_muted)
                                .text_size(fpx(crate::typography::TYPE_CAPTION))
                                .child(hint),
                        ),
                    )
                    .child(crate::ui_primitives::t3k_input(field, crate::ui_primitives::BTN_H_STANDARD)),
            );
        }
        let mut choices = h_flex().flex_wrap().w_full().gap(px(6.));
        for (i, (label, sample)) in [
            ("大写字母", "A–Z"),
            ("小写字母", "a–z"),
            ("数字", "0–9"),
            ("特殊字符", "!@#"),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = self.groups[i];
            choices = choices.child(
                button(
                    ("pw-class", i),
                    if selected { "square-check" } else { "circle" },
                    format!("{}  {sample}", tr(label)),
                    p,
                    selected,
                )
                .h(px(34.))
                .border_1()
                .border_color(if selected { p.accent } else { p.border_subtle })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.groups[i] = !this.groups[i];
                    this.reset_result();
                    cx.notify();
                })),
            );
        }
        fields
            .child(tr("字符类型"))
            .child(choices)
            .child(
                div()
                    .text_color(p.text_muted)
                    .child(tr("每种已选类型至少包含一个字符")),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .text_color(p.text_muted)
                    .child(lucide_svg("shield-check", 16.).text_color(p.accent_text))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(tr("生成的密码不会保存到历史记录")),
                    ),
            )
    }

    fn pane(&self, input: bool, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let json = self.options.tool == Tool::Json;
        let image = if input {
            self.options.image_input()
        } else {
            self.options.image_output()
        };
        let password = self.options.tool == Tool::Password;
        let label = if self.options.tool == Tool::Curl {
            if input {
                t("devToolboxCurl.input")
            } else {
                t("devToolboxCurl.response")
            }
        } else if input && password {
            tr("密码选项")
        } else if image {
            tr("图片预览")
        } else if input && self.options.tool == Tool::Sets {
            tr("集合 A")
        } else if input {
            tr("输入")
        } else if json {
            tr("格式化结果")
        } else {
            tr("结果")
        };
        let mut header = h_flex()
            .w_full()
            .h(px(43.))
            .px(px(12.))
            .gap(px(5.))
            .bg(p.wash)
            .border_b_1()
            .border_color(p.divider)
            .flex_shrink_0()
            .overflow_hidden()
            .text_color(p.text_secondary)
            .text_size(fpx(crate::typography::TYPE_BODY))
            .child(label);
        if let Some(http) = self.media.http.as_ref().filter(|_| !input) {
            let color = match http.status {
                200..=299 => p.success,
                400..=599 => p.danger,
                _ => p.accent_text,
            };
            header = header.child(
                div()
                    .text_color(color)
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .child(format!("{} · HTTP {}", http.method, http.status)),
            );
        }
        header = header.child(div().flex_1());
        if input && self.large.is_some() {
            header = header.child(button("edit", "pencil", tr("回到编辑"), p, false).on_click(
                cx.listener(|this, _, w, cx| {
                    if let Some(doc) = this.large.take() {
                        this.editor.update(cx, |ed, cx| {
                            ed.set_value(doc.text.as_ref().clone(), w, cx);
                            ed.focus(w, cx)
                        });
                        cx.notify();
                    }
                }),
            ));
        } else if !input && !image && !password {
            header = header.child(
                button("find", "search", tr("搜索"), p, self.searching)
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_find(w, cx))),
            );
        }
        let mut pane = v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(p.paper_bg)
            .child(header);
        if !input && self.searching && !image {
            pane = pane.child(
                h_flex()
                    .p(px(5.))
                    .gap(px(2.))
                    .w_full()
                    .flex_shrink_0()
                    .child(div().flex_1().min_w_0().child(crate::ui_primitives::t3k_input(&self.search, crate::ui_primitives::BTN_H_STANDARD)))
                    .child(
                        button("prev", "chevron-up", "", p, false)
                            .on_click(cx.listener(|this, _, _, cx| this.find(true, cx))),
                    )
                    .child(
                        button("next", "chevron-down", "", p, false)
                            .on_click(cx.listener(|this, _, _, cx| this.find(false, cx))),
                    )
                    .child(
                        button("end", "x", "", p, false)
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_find(w, cx))),
                    ),
            );
        }
        let mut body = v_flex()
            .flex_1()
            .w_full()
            .min_h_0()
            .overflow_hidden()
            .py(px(8.))
            .text_size(fpx(crate::typography::TYPE_SUBHEAD));
        if password && input {
            return pane.child(self.password_form(p, cx));
        }
        if image {
            body = body.items_center().justify_center().gap(px(12.)).p(px(16.));
            if let Some(preview) = &self.preview {
                body = body
                    .child(
                        gpui_kit::img(preview.clone())
                            .object_fit(ObjectFit::Contain)
                            .w_full()
                            .flex_1()
                            .min_h_0(),
                    )
                    .child(format!(
                        "{}  ·  {} × {}  ·  {}",
                        self.media.format.to_uppercase(),
                        self.media.width,
                        self.media.height,
                        size_label(self.media.image_bytes.len())
                    ));
            } else if input {
                body = body.child(
                    button("drop-image", "upload", tr("拖入图片或点击选择"), p, true)
                        .on_click(cx.listener(|this, _, w, cx| this.pick(w, cx))),
                );
            }
        } else if input {
            if let Some(doc) = &self.large {
                body = body.child(doc.render(
                    "source",
                    p,
                    self.fail.as_ref().map_or(0..0, |e| e.range.clone()),
                    &self.input_scroll,
                    None,
                ));
            } else {
                let weak = cx.weak_entity();
                body = body.child(
                    Editor::new(&self.editor)
                        .h(gpui_kit::relative(1.))
                        .appearance(false)
                        .bordered(false)
                        .on_paste(move |item, w, cx| {
                            weak.update(cx, |this, cx| this.paste(item, w, cx))
                                .unwrap_or(false)
                        }),
                );
            }
        } else if self.pending_http.is_some()
            || self.media.http.as_ref().is_some_and(|h| h.body.is_empty())
        {
            body = body
                .justify_center()
                .items_center()
                .text_color(p.text_muted)
                .child(if self.pending_http.is_some() {
                    t("devToolboxCurl.sending")
                } else {
                    t("devToolboxCurl.empty")
                });
        } else if let Some(doc) = &self.output {
            body = body.child(self.result_view(doc, p, cx));
        } else {
            body = body
                .justify_center()
                .items_center()
                .text_color(p.text_muted)
                .gap(px(10.))
                .child(
                    lucide_svg(if json { "code-2" } else { "arrow-right" }, 30.)
                        .text_color(p.text_muted),
                )
                .child(crate::ui_primitives::kbd_combo_compact("Ctrl+Enter", p));
        }
        pane.child(body)
    }

    fn footer(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let mut row = h_flex()
            .flex_wrap()
            .w_full()
            .py(px(9.))
            .gap(px(5.))
            .flex_shrink_0()
            .text_size(fpx(crate::typography::TYPE_CAPTION))
            .text_color(p.text_muted);
        if let Some(e) = &self.fail {
            if matches!(
                self.options.tool,
                Tool::Password | Tool::Token | Tool::Qr | Tool::Delimiter | Tool::Sets
            ) || (self.options.tool == Tool::Curl && e.range.is_empty())
            {
                return row.child(
                    div()
                        .text_color(p.danger)
                        .child(errors::localize(&e.message)),
                );
            }
            row = row.child(
                button(
                    "error",
                    "circle-alert",
                    format!(
                        "{} {} · {} {}   {}",
                        tr("行"),
                        e.line,
                        tr("列"),
                        e.column,
                        errors::localize(&e.message)
                    ),
                    p,
                    false,
                )
                .text_color(p.danger)
                .on_click(cx.listener(|this, _, w, cx| this.locate_error(w, cx))),
            );
        } else {
            let label = if self.pending_http.is_some() {
                t("devToolboxCurl.sending").to_string()
            } else if self.busy {
                tr("处理中…").to_string()
            } else if let Some(http) = &self.media.http {
                let kind = if http.body.is_empty() {
                    t("devToolboxCurl.empty")
                } else if self.media.format == "json" {
                    SharedString::from("JSON")
                } else {
                    t("devToolboxCurl.text")
                };
                format!(
                    "{kind}  ·  {} ms  ·  {}   {}",
                    http.elapsed_ms,
                    size_label(http.body.len()),
                    self.note
                )
            } else if self.options.list_tool() && self.output.is_some() {
                format!(
                    "{} {}  ·  {}    {}",
                    self.media.item_count,
                    tr("项"),
                    join_name(self.options.join_with),
                    self.note
                )
            } else if self.preview.is_some() && self.options.image_output() {
                format!(
                    "{} × {}  ·  {}   {}",
                    self.media.width,
                    self.media.height,
                    size_label(self.media.image_bytes.len()),
                    self.note
                )
            } else if let Some(doc) = &self.output {
                format!(
                    "{} {}  ·  {}   {}",
                    doc.chars,
                    tr("字符"),
                    size_label(doc.text.len()),
                    self.note
                )
            } else if !self.note.is_empty() {
                self.note.clone()
            } else {
                match self.options.tool {
                    Tool::Json => tr("拖入 JSON 或粘贴完整内容自动格式化").to_string(),
                    Tool::Diff => t("devToolboxDiff.emptyHint").to_string(),
                    Tool::Curl => t("devToolboxCurl.hint").to_string(),
                    Tool::Cron => t("devToolboxBackend.cron").to_string(),
                    Tool::Regex => t("devToolboxBackend.regex").to_string(),
                    Tool::BackendConvert => t("devToolboxBackend.backendConvert").to_string(),
                    Tool::Hosts => t("devToolboxBackend.hosts").to_string(),
                    Tool::Env => t("devToolboxBackend.env").to_string(),
                    Tool::Text | Tool::Password | Tool::Calculator | Tool::Statistics => {
                        "Ctrl + Enter".to_owned()
                    }
                    Tool::Token => tr("粘贴 JWT 或 Bearer Token").to_string(),
                    Tool::Sets => tr("集合 A").to_string(),
                    Tool::Table => tr("数据表格").to_string(),
                    Tool::Delimiter => tr("粘贴多行文本，按指定分隔符重新连接").to_string(),
                    Tool::Qr => tr(if self.options.qr_generate {
                        "输入要生成二维码的文本或网址"
                    } else {
                        "选择、拖入或粘贴含二维码的图片"
                    })
                    .to_string(),
                    Tool::Time => tr("日期时间或时间戳").to_string(),
                    Tool::Image => {
                        if self.options.image_encode {
                            "PNG · JPEG · GIF · WebP · BMP · ICO · TIFF".into()
                        } else {
                            tr("粘贴 Base64 或 Data URI").to_string()
                        }
                    }
                }
            };
            row = row.child(div().flex_1().min_w_0().overflow_hidden().child(label));
        }
        if self.output.is_some() {
            if self.options.tool == Tool::Password {
                return row.child(
                    button("copy-all", "copy", tr("复制全部"), p, true)
                        .on_click(cx.listener(|this, _, _, cx| this.copy(false, cx))),
                );
            }
            if self.options.tool == Tool::Qr && self.options.qr_generate {
                return row
                    .child(
                        button("copy-qr", "copy", tr("复制二维码"), p, true).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(preview) = &this.preview {
                                    cx.write_to_clipboard(ClipboardItem::new_image(preview));
                                    this.note = tr("已复制").to_string();
                                    cx.notify();
                                }
                            },
                        )),
                    )
                    .child(
                        button("save-qr", "download", tr("保存二维码"), p, false)
                            .on_click(cx.listener(|this, _, w, cx| this.save_as(true, w, cx))),
                    );
            }
            if !self.options.image_output() {
                if self.config.allows(Tool::Table) && (self.options.tool == Tool::Json || (self.options.tool == Tool::Curl && self.media.http.is_some())) {
                    row = row.child(
                        button("to-table", "layout-grid", tr("数据表格"), p, false)
                            .on_click(cx.listener(|this, _, w, cx| {
                                let body = match &this.media.http {
                                    Some(http) => http.body.clone(),
                                    None => this.input(cx),
                                };
                                this.open_table(&body, w, cx);
                            })),
                    );
                }
                if let Some(http) = &self.media.http {
                    if !http.body.is_empty() && self.options.tool == Tool::Curl {
                        if self.config.allows(Tool::Json) {
                            row = row.child(
                                button("curl-to-json", "file-code-2", t("devToolboxBackend.sendToJson"), p, false)
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        if let Some(http) = &this.media.http {
                                            let body = http.body.clone();
                                            this.switch(Tool::Json, w, cx);
                                            this.submit(Source::Paste(body), w, cx);
                                        }
                                    })),
                            );
                        }
                        if self.config.allows(Tool::Diff) {
                            for (id, key, left) in [
                                ("curl-to-diff-l", "devToolboxBackend.sendToDiffLeft", true),
                                ("curl-to-diff-r", "devToolboxBackend.sendToDiffRight", false),
                            ] {
                                row = row.child(button(id, "columns-2", t(key), p, false)
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        let Some(http) = &this.media.http else { return };
                                        let body = http.body.clone();
                                        this.switch(Tool::Diff, w, cx);
                                        let editor = if left {
                                            this.diff.left_label = "cURL Left".into();
                                            &this.diff.left_input
                                        } else {
                                            this.diff.right_label = "cURL Right".into();
                                            &this.diff.right_input
                                        };
                                        editor.update(cx, |ed, cx| ed.set_value(&body, w, cx));
                                        this.schedule_diff_compute(cx);
                                    })));
                            }
                        }
                    }
                }
                row = row.child(
                    button("copy", "copy", tr("复制结果"), p, true)
                        .on_click(cx.listener(|this, _, _, cx| this.copy(false, cx))),
                );
                if self.options.tool == Tool::Image {
                    row = row.child(
                        button("uri", "link", tr("复制 Data URI"), p, false)
                            .on_click(cx.listener(|this, _, _, cx| this.copy(true, cx))),
                    );
                }
                row = row.child(
                    button("save", "download", tr("另存为"), p, false)
                        .on_click(cx.listener(|this, _, w, cx| this.save_as(false, w, cx))),
                );
            }
            if self.options.tool == Tool::Image && self.preview.is_some() {
                row = row.child(
                    button("pic", "image", tr("保存图片"), p, false)
                        .on_click(cx.listener(|this, _, w, cx| this.save_as(true, w, cx))),
                );
            }
        }
        row
    }

    fn keys(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.show_history
            && (self.filter.read(cx).focus_handle(cx).is_focused(w)
                || (self.editing.is_some() && self.remark.read(cx).focus_handle(cx).is_focused(w)))
        {
            return;
        }
        let ctrl = e.keystroke.modifiers.control;
        if self.selection.focus.is_focused(w)
            && self.selection_key(
                e.keystroke.key.as_str(),
                ctrl,
                e.keystroke.modifiers.shift,
                cx,
            )
        {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        match e.keystroke.key.as_str() {
            "enter" if ctrl => {
                if self.options.tool == Tool::Curl && e.is_held {
                    w.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                self.options.pretty = true;
                self.run(w, cx)
            }
            "f" if ctrl
                && !self.options.live()
                && self.options.tool != Tool::Password
                && !self.options.image_output() =>
            {
                self.toggle_find(w, cx)
            }
            "s" if ctrl => self.save_as(
                self.options.image_output()
                    || (self.options.tool == Tool::Image && self.preview.is_some()),
                w,
                cx,
            ),
            "o" if ctrl && self.options.tool != Tool::Password => self.pick(w, cx),
            "v" if ctrl
                && (self.large.is_some() || self.options.image_input())
                && !self
                    .custom_delimiter
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(w) =>
            {
                if let Some(item) = cx.read_from_clipboard() {
                    self.paste(&item, w, cx);
                }
            }
            _ => return,
        }
        w.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for Toolbox {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = GpuiPalette::from_tokens(self.dark, &self.accent);
        let empty = self.config.first_tool().is_none();
        if empty || matches!(
            self.options.tool,
            Tool::Table | Tool::Diff | Tool::Cron | Tool::Regex | Tool::BackendConvert | Tool::Hosts | Tool::Env
        ) {
            let mut work = v_flex().flex_1().min_w_0().h_full().px(px(14.)).bg(p.window_bg);
            if let Some(banner) = self.render_clip_detect_banner(p, cx) {
                work = work.child(banner);
            }
            work = match self.options.tool {
                _ if empty => work.justify_center().items_center().gap(px(12.))
                    .child(tr("所有工具均已关闭"))
                    .child(button("enable-tools", "settings", tr("打开设置中心"), p, true)
                        .on_click(cx.listener(|this, _, _, _| { runtime::settings(this.pid); }))),
                Tool::Table => work.child(self.render_table(p, cx)),
                Tool::Diff => work.child(self.diff_toolbar(p, cx)).child(self.diff_body(p, cx)),
                Tool::Cron => work.child(self.render_cron_tool(p, cx)),
                Tool::Regex => work.child(self.render_regex_tool(p, cx)),
                Tool::BackendConvert => work.child(self.render_backend_convert_tool(p, cx)),
                Tool::Hosts => work.child(self.render_hosts_tool(p, cx)),
                Tool::Env => work.child(self.render_env_tool(p, cx)),
                _ => work,
            };
            let main = h_flex()
                .w_full()
                .flex_1()
                .min_h_0()
                .child(self.sidebar(p, cx))
                .child(work);
            return v_flex()
                .size_full()
                .bg(p.window_bg)
                .text_color(p.text_primary)
                .text_size(fpx(crate::typography::TYPE_BODY))
                .track_focus(&self.focus)
                .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                    if this.options.tool == Tool::Table && this.config.allows(Tool::Table)
                        && e.keystroke.modifiers.control && e.keystroke.key == "enter"
                    {
                        this.refresh_table(cx);
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                .child(
                    TitleBar::new()
                        .bg(p.sidebar_bg)
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .child(
                            h_flex()
                                .h_full()
                                .items_center()
                                .gap(px(8.))
                                .pl(px(12.))
                                .child(
                                    lucide_svg("wrench", 14.).text_color(p.accent_text),
                                )
                                .child(
                                    div()
                                        .text_size(fpx(crate::typography::TYPE_CAPTION))
                                        .text_color(p.text_primary)
                                        .child(format!("Tools3000 · {}", tr("开发工具箱"))),
                                ),
                        ),
                )
                .child(main);
        }
        let mut work = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(14.))
            .bg(p.window_bg);
        if let Some(banner) = self.render_clip_detect_banner(p, cx) {
            work = work.child(banner);
        }
        work = work.child(self.toolbar(p, cx));
        if self.options.tool == Tool::Curl {
            work = work.child(self.render_curl_env_bar(p, cx));
        }
        if self.options.live() {
            work = work.child(self.live_view(p, cx));
        } else {
            if !matches!(self.options.tool, Tool::Json | Tool::Password) {
                work = work.child(self.parameters(p, cx));
            }
            if self.options.list_tool() {
                work = work.child(self.set_controls(p, cx));
            }
            let split = h_resizable("editors")
                .with_state(&self.panels)
                .child(
                    resizable_panel()
                        .size_range(px(130.)..px(5000.))
                        .child(if self.options.tool == Tool::Sets {
                            self.set_inputs(self.pane(true, p, cx))
                        } else {
                            self.pane(true, p, cx)
                        }),
                )
                .child(
                    resizable_panel()
                        .size_range(px(130.)..px(5000.))
                        .child(self.pane(false, p, cx)),
                );
            work = work
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .rounded(px(9.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(p.border_subtle)
                        .child(split),
                )
                .child(self.footer(p, cx));
        }
        let mut main = h_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .child(self.sidebar(p, cx))
            .child(work);
        if self.show_history {
            main = main.child(self.history_panel(p, cx));
        }
        v_flex()
            .size_full()
            .bg(p.window_bg)
            .text_color(p.text_primary)
            .text_size(fpx(crate::typography::TYPE_BODY))
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::keys))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, w, cx| {
                if let Some(path) = paths.paths().first() {
                    this.file(path.clone(), w, cx)
                }
            }))
            .child(
                TitleBar::new().child(
                    h_flex()
                        .gap(px(9.))
                        .pl(px(12.))
                        .child(lucide_svg("terminal", 17.).text_color(p.accent_text))
                        .child(tr("开发工具箱")),
                ),
            )
            .child(main)
    }
}

impl Toolbox {
    fn history_row(
        &self,
        record: &history::Record,
        caption: String,
        date: String,
        p: GpuiPalette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = record.id.clone();
        let pinned = record.pinned_at_ms.is_some();
        let editing = self.editing.as_ref() == Some(&id);
        let mut row = v_flex()
            .id(SharedString::from(id.clone()))
            .w_full()
            .h(px(102.))
            .justify_center()
            .overflow_hidden()
            .gap(px(2.))
            .px(px(8.))
            .border_b_1()
            .border_color(p.divider)
            .when(pinned, |item| item.bg(p.accent_soft))
            .when(editing, |item| item.bg(p.wash));
        let mut header = h_flex()
            .w_full()
            .h(px(30.))
            .text_color(p.accent_text)
            .child(div().min_w_0().flex_1().truncate().child(caption));
        if editing {
            header = header.child(tr("编辑备注"));
            return row
                .child(header)
                .child(
                    crate::ui_primitives::t3k_input(&self.remark, crate::ui_primitives::BTN_H_STANDARD)
                        .cleanable(true)
                        .disabled(self.changing_history),
                )
                .child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(6.))
                        .child(button("cancel-note", "", tr("取消"), p, false).on_click(
                            cx.listener(|this, _, w, cx| {
                                this.editing = None;
                                this.history_error = None;
                                this.focus_input(w, cx);
                                cx.notify();
                            }),
                        ))
                        .child(
                            button("save-note", "check", tr("保存"), p, true)
                                .on_click(cx.listener(|this, _, w, cx| this.save_remark(w, cx))),
                        ),
                );
        }
        let pin_id = id.clone();
        let edit_id = id.clone();
        let delete_id = id.clone();
        let has_note = !record.remark.is_empty();
        header = header
            .child(
                button("pin", "pin", "", p, pinned)
                    .when(pinned, |el| el.bg(p.paper_bg))
                    .tooltip(move |w, cx| {
                        Tooltip::new(tr(if pinned { "取消置顶" } else { "置顶" })).build(w, cx)
                    })
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.change_history(history::Change::Pin(pin_id.clone(), !pinned), w, cx);
                    })),
            )
            .child(
                button("remark", "pencil", "", p, has_note)
                    .tooltip(move |w, cx| {
                        Tooltip::new(tr(if has_note {
                            "编辑备注"
                        } else {
                            "添加备注"
                        }))
                        .build(w, cx)
                    })
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        if this.changing_history {
                            return;
                        }
                        let Some(item) = this.rows.iter().find(|r| r.id == edit_id) else {
                            return;
                        };
                        this.remark.update(cx, |field, cx| {
                            field.set_value(item.remark.clone(), w, cx);
                            field.focus(w, cx);
                            field.select_all(w, cx);
                        });
                        this.editing = Some(edit_id.clone());
                        this.confirm = false;
                        this.history_error = None;
                        cx.notify();
                    })),
            )
            .child(
                button("delete", "trash-2", "", p, false)
                    .tooltip(|w, cx| Tooltip::new(tr("删除")).build(w, cx))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.change_history(history::Change::Delete(delete_id.clone()), w, cx);
                    })),
            );
        let category = record.options.tool.into();
        row = row
            .cursor_pointer()
            .hover(move |s| {
                s.bg(if pinned {
                    p.wash_strong
                } else {
                    p.surface_hover
                })
            })
            .on_click(cx.listener(move |this, _, w, cx| {
                this.submit(Source::History(category, id.clone()), w, cx)
            }))
            .child(header);
        if has_note {
            let remark = record.remark.clone();
            row = row.child(
                div()
                    .id("remark-text")
                    .w_full()
                    .truncate()
                    .font_weight(crate::typography::WEIGHT_STRONG)
                    .text_color(p.text_primary)
                    .child(remark.clone())
                    .tooltip(move |w, cx| Tooltip::new(remark.clone()).build(w, cx)),
            );
        }
        row.child(
            div()
                .truncate()
                .w_full()
                .text_color(p.text_secondary)
                .child(record.summary.clone()),
        )
        .child(
            div()
                .text_size(fpx(crate::typography::TYPE_CAPTION))
                .text_color(p.text_muted)
                .child(format!(
                    "{date}   ·   {}",
                    size_label(record.size_bytes as usize)
                )),
        )
    }

    fn history_panel(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let json = self.options.tool == Tool::Json;
        let mut panel = v_flex()
            .w(px(304.))
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .bg(p.paper_bg)
            .border_l_1()
            .border_color(p.divider)
            .p(px(11.))
            .gap(px(9.))
            .child(h_flex().justify_between().child(tr("历史记录")).child(
                button("hide", "x", "", p, false).on_click(cx.listener(|this, _, w, cx| {
                    this.show_history = false;
                    this.editing = None;
                    this.focus_input(w, cx);
                    cx.notify()
                })),
            ))
            .child(crate::ui_primitives::t3k_input(&self.filter, crate::ui_primitives::BTN_H_STANDARD));
        if !json && self.options.tool != Tool::Curl {
            let mut choices = h_flex().flex_wrap().gap(px(2.));
            for (ix, k) in [
                None,
                Some(Tool::Text),
                Some(Tool::Time),
                Some(Tool::Image),
                Some(Tool::Token),
                Some(Tool::Qr),
                Some(Tool::Calculator),
                Some(Tool::Statistics),
                Some(Tool::Delimiter),
                Some(Tool::Sets),
            ]
            .into_iter()
            .enumerate()
            {
                if k.is_some_and(|tool| !self.config.allows(tool)) { continue; }
                choices = choices.child(
                    button(
                        ("filter", ix),
                        "",
                        k.map(name).unwrap_or_else(|| tr("全部")),
                        p,
                        self.kind == k,
                    )
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.kind = k;
                        cx.notify()
                    })),
                );
            }
            panel = panel.child(choices);
        } else if json {
            let mut choices = h_flex().flex_wrap().gap(px(2.));
            for (ix, (kind, label)) in [
                (None, "全部"),
                (Some(true), "格式化"),
                (Some(false), "压缩"),
            ]
            .into_iter()
            .enumerate()
            {
                choices = choices.child(
                    button(
                        ("json-kind", ix),
                        "",
                        tr(label),
                        p,
                        self.pretty_filter == kind,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pretty_filter = kind;
                        cx.notify()
                    })),
                );
            }
            panel = panel.child(choices);
        }
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, r)| {
                let matches = if json {
                    self.pretty_filter.is_none_or(|v| r.options.pretty == v)
                } else {
                    self.kind.is_none_or(|v| v == r.options.tool)
                };
                matches.then_some(index)
            })
            .collect();
        let mut list = v_flex().w_full().flex_1().min_h_0();
        if rows.is_empty() {
            list = list
                .items_center()
                .justify_center()
                .text_color(p.text_muted)
                .child(tr("暂无记录"))
        } else {
            list = list.child(
                gpui_kit::uniform_list(
                    "histories",
                    rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|ix| {
                                let record = this.rows.get(*rows.get(ix)?)?;
                                let options = record.options;
                                let caption = match options.tool {
                                    Tool::Json => if options.pretty {
                                        tr("格式化")
                                    } else {
                                        tr("压缩")
                                    }
                                    .to_string(),
                                    Tool::Text => format!(
                                        "{} → {}",
                                        encoding(options.from),
                                        encoding(options.to)
                                    ),
                                    Tool::Image => if options.image_encode {
                                        tr("图片转 Base64")
                                    } else {
                                        tr("Base64 转图片")
                                    }
                                    .to_string(),
                                    Tool::Qr => tr(if options.qr_generate {
                                        "生成二维码"
                                    } else {
                                        "解析二维码"
                                    })
                                    .to_string(),
                                    Tool::Delimiter => format!(
                                        "{} · {}",
                                        name(Tool::Delimiter),
                                        join_name(options.join_with)
                                    ),
                                    tool => name(tool).to_string(),
                                };
                                let date =
                                    chrono::DateTime::from_timestamp_millis(record.timestamp_ms)
                                        .map(|t| {
                                            t.with_timezone(&chrono::Local)
                                                .format("%Y-%m-%d %H:%M:%S")
                                                .to_string()
                                        })
                                        .unwrap_or_default();
                                Some(this.history_row(record, caption, date, p, cx))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .track_scroll(&self.history_scroll),
            );
        }
        panel = panel.child(list).child(
            div()
                .text_color(p.text_muted)
                .text_size(fpx(crate::typography::TYPE_CAPTION))
                .child(if self.options.tool == Tool::Curl {
                    t("devToolboxCurl.plainHistory")
                } else {
                    tr("本地明文保存")
                }),
        );
        if let Some(msg) = &self.history_error {
            panel = panel.child(div().text_color(p.danger).child(msg.clone()));
        }
        if self.confirm {
            panel = panel.child(
                div()
                    .text_color(p.danger)
                    .child(tr("清空时也会删除置顶记录")),
            );
        }
        let mut footer = h_flex().w_full().flex_wrap().justify_between();
        if self.confirm {
            footer = footer
                .child(
                    button("confirm", "trash-2", tr("确认清空"), p, false)
                        .text_color(p.danger)
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.change_history(history::Change::Clear, w, cx)
                        })),
                )
                .child(
                    button("cancel", "", tr("取消"), p, false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.confirm = false;
                            cx.notify()
                        },
                    )),
                );
        } else {
            let idx = self.pause_index();
            if self.config.limits[self.idx()].enabled {
                let paused = self.paused[idx];
                footer = footer.child(
                    button(
                        "pause",
                        if paused { "play" } else { "pause" },
                        if paused {
                            tr("继续记录")
                        } else {
                            tr("暂停记录")
                        },
                        p,
                        paused,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.paused[idx] = !this.paused[idx];
                        cx.notify()
                    })),
                );
            } else {
                footer = footer.child(tr("已关闭历史"))
            }
            footer = footer.child(
                button("erase", "trash-2", tr("清空历史"), p, false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.confirm = true;
                        cx.notify()
                    },
                )),
            );
        }
        panel.child(footer)
    }
}
