//! GPUI views for Cron parser, Regex tester, and Backend format/config/case converter.
use super::*;
use crate::assets_icons::lucide_svg;
use crate::i18n::t;
use crate::typography::fpx;
use engine::backend_convert::{self, ConvertMode};
use engine::cron::{
    self, CronAnalysis, CronBuilderSpec, CronFlavor, CronScheduleKind, CronWeekdayChoice,
    CRON_PRESETS,
};
use engine::regex_tool::{self, RegexResult, REGEX_TEMPLATES};
use gpui_kit::{
    component::input::{Input, InputEvent, InputState, Textarea, TextareaState},
    Div,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CronDropdown {
    Flavor,
    Kind,
    Interval,
    Hour,
    Minute,
    Second,
    Weekday,
    Day,
    Year,
}

pub(super) struct BackendViewsState {
    pub cron_input: Entity<InputState>,
    pub cron_result: CronAnalysis,
    pub cron_builder: CronBuilderSpec,
    pub cron_dropdown: Option<CronDropdown>,

    pub regex_pattern: Entity<InputState>,
    pub regex_replace: Entity<InputState>,
    pub regex_text: Entity<TextareaState>,
    pub regex_case_i: bool,
    pub regex_multiline: bool,
    pub regex_dotall: bool,
    pub regex_result: RegexResult,

    pub convert_mode: ConvertMode,
    pub convert_input: Entity<TextareaState>,
    pub convert_output: String,
    pub convert_error: Option<String>,
}

impl BackendViewsState {
    pub(super) fn refresh_placeholders(&self, w: &mut Window, cx: &mut Context<Toolbox>) {
        self.cron_input.update(cx, |ed, cx| ed.set_placeholder(SharedString::from("*/5 * * * *"), w, cx));
        self.regex_pattern.update(cx, |ed, cx| ed.set_placeholder(t("devToolboxBackend.regexPlaceholder"), w, cx));
        self.regex_replace.update(cx, |ed, cx| ed.set_placeholder(t("devToolboxBackend.replacePlaceholder"), w, cx));
        self.regex_text.update(cx, |ed, cx| ed.set_placeholder(t("devToolboxBackend.sampleTextPlaceholder"), w, cx));
        self.convert_input.update(cx, |ed, cx| ed.set_placeholder(t("devToolboxBackend.convertPlaceholder"), w, cx));
    }

    pub fn new(w: &mut Window, cx: &mut Context<Toolbox>) -> Self {
        let cron_input = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value("*/5 * * * *")
                .placeholder("*/5 * * * *")
        });
        let cron_result = cron::analyze_cron("*/5 * * * *");
        cx.subscribe_in(&cron_input, w, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change | InputEvent::PressEnter { .. }) {
                let expr = this.backend.cron_input.read(cx).value().to_string();
                this.backend.cron_result = cron::analyze_cron(&expr);
                cx.notify();
            }
        })
        .detach();

        let regex_pattern = cx.new(|cx| {
            InputState::new(w, cx).placeholder(t("devToolboxBackend.regexPlaceholder"))
        });
        let regex_replace = cx.new(|cx| {
            InputState::new(w, cx).placeholder(t("devToolboxBackend.replacePlaceholder"))
        });
        let regex_text = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder(t("devToolboxBackend.sampleTextPlaceholder"))
                .rows(7)
                .soft_wrap(true)
        });
        for field in [&regex_pattern, &regex_replace] {
            cx.subscribe_in(field, w, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change | InputEvent::PressEnter { .. }) {
                    this.recompute_regex(cx);
                }
            })
            .detach();
        }
        cx.subscribe_in(&regex_text, w, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.recompute_regex(cx);
            }
        })
        .detach();

        let convert_input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder(t("devToolboxBackend.convertPlaceholder"))
                .rows(8)
                .soft_wrap(true)
        });
        cx.subscribe_in(&convert_input, w, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) && this.options.tool == Tool::BackendConvert {
                this.recompute_backend_convert(cx);
            }
        })
        .detach();

        Self {
            cron_input,
            cron_result,
            cron_builder: CronBuilderSpec::default(),
            cron_dropdown: None,
            regex_pattern,
            regex_replace,
            regex_text,
            regex_case_i: false,
            regex_multiline: true,
            regex_dotall: false,
            regex_result: RegexResult::default(),
            convert_mode: ConvertMode::AutoToJson,
            convert_input,
            convert_output: String::new(),
            convert_error: None,
        }
    }
}

impl Toolbox {
    pub(super) fn recompute_regex(&mut self, cx: &mut Context<Self>) {
        let pat = self.backend.regex_pattern.read(cx).value().to_string();
        let rep = self.backend.regex_replace.read(cx).value().to_string();
        let text = self.backend.regex_text.read(cx).value().to_string();
        self.backend.regex_result = regex_tool::run_regex(
            &pat,
            self.backend.regex_case_i,
            self.backend.regex_multiline,
            self.backend.regex_dotall,
            &text,
            &rep,
        );
        cx.notify();
    }

    pub(super) fn recompute_backend_convert(&mut self, cx: &mut Context<Self>) {
        let raw = self.backend.convert_input.read(cx).value().to_string();
        if raw.trim().is_empty() {
            self.backend.convert_output.clear();
            self.backend.convert_error = None;
            cx.notify();
            return;
        }
        match backend_convert::convert(&raw, self.backend.convert_mode) {
            Ok(out) => {
                self.backend.convert_output = out;
                self.backend.convert_error = None;
            }
            Err(e) => {
                self.backend.convert_output.clear();
                self.backend.convert_error = Some(e);
            }
        }
        cx.notify();
    }

    pub(super) fn apply_cron_builder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let expr = cron::build_cron(&self.backend.cron_builder);
        self.backend
            .cron_input
            .update(cx, |ed, cx| ed.set_value(&expr, w, cx));
        self.backend.cron_result = cron::analyze_cron(&expr);
        self.backend.cron_dropdown = None;
        cx.notify();
    }

    pub(super) fn render_cron_tool(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let res = &self.backend.cron_result;
        let spec = &self.backend.cron_builder;
        let open = self.backend.cron_dropdown;
        let mut root = v_flex().w_full().flex_1().min_h_0().gap(px(10.)).py(px(10.));

        root = root.child(
            h_flex()
                .w_full()
                .gap(px(8.))
                .child(div().flex_1().child(crate::ui_primitives::t3k_input(&self.backend.cron_input, crate::ui_primitives::BTN_H_STANDARD)))
                .child(
                    view::button("cron-copy-expr", "copy", t("devToolboxBackend.copyExpr"), p, false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let text = this.backend.cron_input.read(cx).value().to_string();
                            if !text.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                this.note = tr("已复制").to_string();
                                cx.notify();
                            }
                        })),
                )
                .child(
                    view::button("cron-copy", "copy", t("devToolboxBackend.copyRuns"), p, false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let text = this.backend.cron_result.next_runs.join("\n");
                            if !text.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                this.note = tr("已复制").to_string();
                                cx.notify();
                            }
                        })),
                ),
        );

        let flavor_label = match spec.flavor {
            CronFlavor::Linux5 => t("devToolboxBackend.cronLinux5"),
            CronFlavor::SpringQuartz6 => t("devToolboxBackend.cronSpring6"),
            CronFlavor::Quartz7 => t("devToolboxBackend.cronQuartz7"),
        };
        let kind_label = match spec.kind {
            CronScheduleKind::EveryNSeconds => t("devToolboxBackend.cronEverySec"),
            CronScheduleKind::EveryNMinutes => t("devToolboxBackend.cronEveryMin"),
            CronScheduleKind::HourlyAtMinute => t("devToolboxBackend.cronHourly"),
            CronScheduleKind::DailyAt => t("devToolboxBackend.cronDaily"),
            CronScheduleKind::WeeklyAt => t("devToolboxBackend.cronWeekly"),
            CronScheduleKind::MonthlyAtDay => t("devToolboxBackend.cronMonthlyDay"),
            CronScheduleKind::MonthlyLastDay => t("devToolboxBackend.cronMonthlyLast"),
        };
        let weekday_label = |w: CronWeekdayChoice| match w {
            CronWeekdayChoice::Workdays => t("devToolboxBackend.wkWorkdays"),
            CronWeekdayChoice::Weekend => t("devToolboxBackend.wkWeekend"),
            CronWeekdayChoice::Mon => t("devToolboxBackend.wkMon"),
            CronWeekdayChoice::Tue => t("devToolboxBackend.wkTue"),
            CronWeekdayChoice::Wed => t("devToolboxBackend.wkWed"),
            CronWeekdayChoice::Thu => t("devToolboxBackend.wkThu"),
            CronWeekdayChoice::Fri => t("devToolboxBackend.wkFri"),
            CronWeekdayChoice::Sat => t("devToolboxBackend.wkSat"),
            CronWeekdayChoice::Sun => t("devToolboxBackend.wkSun"),
        };

        let drop_btn = |id: &'static str, lbl: String, dd: CronDropdown, cx: &mut Context<Self>| {
            let active = open == Some(dd);
            view::button(id, "", lbl, p, active)
                .h(px(28.))
                .border_1()
                .border_color(if active { p.accent_text } else { p.border_subtle })
                .bg(p.surface_bg)
                .child(lucide_svg("chevron-down", 13.).text_color(p.text_secondary))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.backend.cron_dropdown = if this.backend.cron_dropdown == Some(dd) {
                        None
                    } else {
                        Some(dd)
                    };
                    cx.notify();
                }))
        };

        let mut builder_row = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(6.))
            .items_center()
            .child(
                div()
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .text_color(p.text_muted)
                    .child(t("devToolboxBackend.cronBuilder")),
            )
            .child(drop_btn("cb-flavor", flavor_label.to_string(), CronDropdown::Flavor, cx))
            .child(drop_btn("cb-kind", kind_label.to_string(), CronDropdown::Kind, cx));

        if matches!(spec.kind, CronScheduleKind::EveryNSeconds | CronScheduleKind::EveryNMinutes) {
            builder_row = builder_row.child(drop_btn(
                "cb-interval",
                format!("N={}", spec.interval),
                CronDropdown::Interval,
                cx,
            ));
        }
        if spec.kind == CronScheduleKind::WeeklyAt {
            builder_row = builder_row.child(drop_btn(
                "cb-weekday",
                weekday_label(spec.weekday).to_string(),
                CronDropdown::Weekday,
                cx,
            ));
        }
        if spec.kind == CronScheduleKind::MonthlyAtDay {
            builder_row = builder_row.child(drop_btn(
                "cb-day",
                format!("{}{}", spec.day, t("devToolboxBackend.unitDay")),
                CronDropdown::Day,
                cx,
            ));
        }
        if matches!(
            spec.kind,
            CronScheduleKind::DailyAt
                | CronScheduleKind::WeeklyAt
                | CronScheduleKind::MonthlyAtDay
                | CronScheduleKind::MonthlyLastDay
        ) {
            builder_row = builder_row.child(drop_btn(
                "cb-hour",
                format!("{:02}h", spec.hour),
                CronDropdown::Hour,
                cx,
            ));
        }
        if matches!(
            spec.kind,
            CronScheduleKind::HourlyAtMinute
                | CronScheduleKind::DailyAt
                | CronScheduleKind::WeeklyAt
                | CronScheduleKind::MonthlyAtDay
                | CronScheduleKind::MonthlyLastDay
        ) {
            builder_row = builder_row.child(drop_btn(
                "cb-min",
                format!("{:02}m", spec.minute),
                CronDropdown::Minute,
                cx,
            ));
        }
        if spec.flavor != CronFlavor::Linux5 && spec.kind != CronScheduleKind::EveryNSeconds {
            builder_row = builder_row.child(drop_btn(
                "cb-sec",
                format!("{:02}s", spec.second),
                CronDropdown::Second,
                cx,
            ));
        }
        if spec.flavor == CronFlavor::Quartz7 {
            builder_row = builder_row.child(drop_btn(
                "cb-year",
                format!("Y={}", spec.year),
                CronDropdown::Year,
                cx,
            ));
        }

        let mut builder_box = v_flex()
            .w_full()
            .p(px(8.))
            .gap(px(6.))
            .rounded(px(8.))
            .bg(p.surface_bg)
            .border_1()
            .border_color(p.border_subtle)
            .child(builder_row);

        if let Some(dd) = open {
            let mut opts_row = h_flex().w_full().flex_wrap().gap(px(4.)).pt(px(4.)).border_t_1().border_color(p.border_subtle);
            match dd {
                CronDropdown::Flavor => {
                    for (ix, (fl, lbl)) in [
                        (CronFlavor::Linux5, t("devToolboxBackend.cronLinux5")),
                        (CronFlavor::SpringQuartz6, t("devToolboxBackend.cronSpring6")),
                        (CronFlavor::Quartz7, t("devToolboxBackend.cronQuartz7")),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        opts_row = opts_row.child(
                            view::button(("cb-fl-o", ix), "", lbl, p, spec.flavor == fl)
                                .h(px(25.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.backend.cron_builder.flavor = fl;
                                    this.apply_cron_builder(w, cx);
                                })),
                        );
                    }
                }
                CronDropdown::Kind => {
                    for (ix, (kd, lbl)) in [
                        (CronScheduleKind::EveryNSeconds, t("devToolboxBackend.cronEverySec")),
                        (CronScheduleKind::EveryNMinutes, t("devToolboxBackend.cronEveryMin")),
                        (CronScheduleKind::HourlyAtMinute, t("devToolboxBackend.cronHourly")),
                        (CronScheduleKind::DailyAt, t("devToolboxBackend.cronDaily")),
                        (CronScheduleKind::WeeklyAt, t("devToolboxBackend.cronWeekly")),
                        (CronScheduleKind::MonthlyAtDay, t("devToolboxBackend.cronMonthlyDay")),
                        (CronScheduleKind::MonthlyLastDay, t("devToolboxBackend.cronMonthlyLast")),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        opts_row = opts_row.child(
                            view::button(("cb-kd-o", ix), "", lbl, p, spec.kind == kd)
                                .h(px(25.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.backend.cron_builder.kind = kd;
                                    if matches!(kd, CronScheduleKind::EveryNSeconds | CronScheduleKind::MonthlyLastDay)
                                        && this.backend.cron_builder.flavor == CronFlavor::Linux5
                                    {
                                        this.backend.cron_builder.flavor = CronFlavor::SpringQuartz6;
                                    }
                                    this.apply_cron_builder(w, cx);
                                })),
                        );
                    }
                }
                CronDropdown::Interval => {
                    for (ix, n) in [1u32, 2, 3, 5, 10, 15, 20, 30].into_iter().enumerate() {
                        opts_row = opts_row.child(
                            view::button(("cb-iv-o", ix), "", format!("{n}"), p, spec.interval == n)
                                .h(px(25.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.backend.cron_builder.interval = n;
                                    this.apply_cron_builder(w, cx);
                                })),
                        );
                    }
                }
                CronDropdown::Hour => {
                    for h in 0u32..24 {
                        opts_row = opts_row.child(
                            view::button(("cb-hr-o", h as usize), "", format!("{h:02}"), p, spec.hour == h)
                                .h(px(24.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.backend.cron_builder.hour = h;
                                    this.apply_cron_builder(w, cx);
                                })),
                        );
                    }
                }
                CronDropdown::Minute => {
                    for (ix, m) in [0u32, 5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 1, 2, 3, 59].into_iter().enumerate() {
                        opts_row = opts_row.child(
                            view::button(("cb-mn-o", ix), "", format!("{m:02}"), p, spec.minute == m)
                                .h(px(24.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.backend.cron_builder.minute = m;
                                    this.apply_cron_builder(w, cx);
                                })),
                        );
                    }
                }
                CronDropdown::Second => {
                    for (ix, s) in [0u32, 5, 10, 15, 20, 30, 45].into_iter().enumerate() {
                        opts_row = opts_row.child(
                            view::button(("cb-sc-o", ix), "", format!("{s:02}"), p, spec.second == s)
                                .h(px(24.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.backend.cron_builder.second = s;
                                    this.apply_cron_builder(w, cx);
                                })),
                        );
                    }
                }
                CronDropdown::Weekday => {
                    for (ix, wk) in CronWeekdayChoice::ALL.into_iter().enumerate() {
                        opts_row = opts_row.child(
                            view::button(("cb-wk-o", ix), "", weekday_label(wk), p, spec.weekday == wk)
                                .h(px(25.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.backend.cron_builder.weekday = wk;
                                    this.apply_cron_builder(w, cx);
                                })),
                        );
                    }
                }
                CronDropdown::Day => {
                    for d in 1u32..=31 {
                        opts_row = opts_row.child(
                            view::button(("cb-dy-o", d as usize), "", format!("{d}"), p, spec.day == d)
                                .h(px(24.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.backend.cron_builder.day = d;
                                    this.apply_cron_builder(w, cx);
                                })),
                        );
                    }
                }
                CronDropdown::Year => {
                    for (ix, yr) in ["*", "2026", "2027", "2026-2030", "2026-2035"].into_iter().enumerate() {
                        let ys = yr.to_string();
                        opts_row = opts_row.child(
                            view::button(("cb-yr-o", ix), "", yr, p, spec.year == yr)
                                .h(px(25.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.backend.cron_builder.year = ys.clone();
                                    this.apply_cron_builder(w, cx);
                                })),
                        );
                    }
                }
            }
            builder_box = builder_box.child(opts_row);
        }
        root = root.child(builder_box);

        let mut presets = h_flex().w_full().flex_wrap().gap(px(5.));
        for (ix, (expr, label)) in CRON_PRESETS.iter().enumerate() {
            let expr_s = (*expr).to_string();
            presets = presets.child(
                view::button(("cron-preset", ix), "", format!("{expr} · {label}"), p, false)
                    .h(px(26.))
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.backend
                            .cron_input
                            .update(cx, |ed, cx| ed.set_value(&expr_s, w, cx));
                        this.backend.cron_result = cron::analyze_cron(&expr_s);
                        cx.notify();
                    })),
            );
        }
        root = root.child(presets);

        if let Some(err) = &res.error {
            return root.child(
                div()
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(p.surface_bg)
                    .border_1()
                    .border_color(p.danger)
                    .text_color(p.danger)
                    .child(err.clone()),
            );
        }

        root = root.child(
            v_flex()
                .w_full()
                .p(px(12.))
                .gap(px(4.))
                .rounded(px(8.))
                .bg(p.surface_bg)
                .border_1()
                .border_color(p.border_subtle)
                .child(
                    div()
                        .text_size(fpx(crate::typography::TYPE_CAPTION))
                        .text_color(p.text_muted)
                        .child(res.flavor.clone()),
                )
                .child(
                    div()
                        .text_color(p.accent_text)
                        .child(res.chinese_summary.clone()),
                ),
        );

        let mut list = v_flex()
            .id("cron-runs")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(10.))
            .gap(px(6.))
            .rounded(px(8.))
            .bg(p.surface_bg)
            .border_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .text_color(p.text_muted)
                    .child(t("devToolboxBackend.next10Runs")),
            );
        for (i, run) in res.next_runs.iter().enumerate() {
            list = list.child(
                h_flex()
                    .gap(px(10.))
                    .child(
                        div()
                            .w(px(24.))
                            .text_color(p.text_muted)
                            .child(format!("#{}", i + 1)),
                    )
                    .child(div().text_color(p.text_primary).child(run.clone())),
            );
        }
        root.child(list)
    }

    pub(super) fn render_regex_tool(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let res = &self.backend.regex_result;
        let mut root = v_flex().w_full().flex_1().min_h_0().gap(px(8.)).py(px(10.));

        root = root.child(
            h_flex()
                .w_full()
                .gap(px(6.))
                .child(div().flex_1().child(crate::ui_primitives::t3k_input(&self.backend.regex_pattern, crate::ui_primitives::BTN_H_STANDARD)))
                .child(
                    view::button("re-i", "", "i", p, self.backend.regex_case_i).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.backend.regex_case_i = !this.backend.regex_case_i;
                            this.recompute_regex(cx);
                        }),
                    ),
                )
                .child(
                    view::button("re-m", "", "m", p, self.backend.regex_multiline).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.backend.regex_multiline = !this.backend.regex_multiline;
                            this.recompute_regex(cx);
                        }),
                    ),
                )
                .child(
                    view::button("re-s", "", "s", p, self.backend.regex_dotall).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.backend.regex_dotall = !this.backend.regex_dotall;
                            this.recompute_regex(cx);
                        }),
                    ),
                ),
        );

        let mut tpl_row = h_flex().w_full().flex_wrap().gap(px(5.));
        for (ix, (label, pat, _desc)) in REGEX_TEMPLATES.iter().enumerate() {
            let pat_s = (*pat).to_string();
            tpl_row = tpl_row.child(
                view::button(("re-tpl", ix), "", *label, p, false)
                    .h(px(25.))
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.backend
                            .regex_pattern
                            .update(cx, |ed, cx| ed.set_value(&pat_s, w, cx));
                        this.recompute_regex(cx);
                    })),
            );
        }
        root = root.child(tpl_row);

        root = root.child(
            h_flex()
                .w_full()
                .gap(px(6.))
                .child(div().flex_1().child(crate::ui_primitives::t3k_input(&self.backend.regex_replace, crate::ui_primitives::BTN_H_STANDARD)))
                .child(
                    view::button("re-copy-rep", "copy", t("devToolboxBackend.copyReplaced"), p, false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let s = this.backend.regex_result.replaced_text.clone();
                            if !s.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(s));
                                this.note = tr("已复制").to_string();
                                cx.notify();
                            }
                        })),
                ),
        );

        root = root.child(
            div()
                .w_full()
                .h(px(136.))
                .rounded(px(8.))
                .border_1()
                .border_color(p.border_subtle)
                .bg(p.surface_bg)
                .overflow_hidden()
                .child(Textarea::new(&self.backend.regex_text)),
        );

        if let Some(err) = &res.error {
            return root.child(div().text_color(p.danger).child(err.clone()));
        }

        let summary = format!(
            "{} {}{}",
            t("devToolboxBackend.matchCount"),
            res.total_matches,
            if res.truncated { "+" } else { "" }
        );
        let mut out = v_flex()
            .id("regex-out")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(10.))
            .gap(px(5.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_bg)
            .child(
                div()
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .text_color(p.accent_text)
                    .child(summary),
            );
        for m in &res.matches {
            let group_txt = if m.groups.is_empty() {
                String::new()
            } else {
                format!("  [{}]", m.groups.join(" | "))
            };
            out = out.child(
                h_flex()
                    .gap(px(8.))
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .child(div().text_color(p.text_muted).child(format!("L{}", m.line)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(p.text_primary)
                            .child(format!("{}{}", m.full, group_txt)),
                    ),
            );
        }
        if !res.replaced_text.is_empty() {
            out = out.child(
                div()
                    .mt(px(8.))
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .text_color(p.success)
                    .child(res.replaced_text.clone()),
            );
        }
        root.child(out)
    }

    pub(super) fn render_backend_convert_tool(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let mut root = v_flex().w_full().flex_1().min_h_0().gap(px(8.)).py(px(10.));
        let mut modes = h_flex().w_full().flex_wrap().gap(px(4.));
        for (ix, mode) in ConvertMode::ALL.into_iter().enumerate() {
            modes = modes.child(
                view::button(
                    ("bc-mode", ix),
                    "",
                    mode.short_label(),
                    p,
                    self.backend.convert_mode == mode,
                )
                .h(px(25.))
                .text_size(fpx(crate::typography::TYPE_CAPTION))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.backend.convert_mode = mode;
                    this.recompute_backend_convert(cx);
                })),
            );
        }
        root = root.child(modes);

        let left = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(8.))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_bg)
            .overflow_hidden()
            .child(Textarea::new(&self.backend.convert_input));

        let right_text = if let Some(err) = &self.backend.convert_error {
            err.clone()
        } else {
            self.backend.convert_output.clone()
        };
        let right = div()
            .id("bc-output")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_bg)
            .text_size(fpx(crate::typography::TYPE_CAPTION))
            .text_color(if self.backend.convert_error.is_some() {
                p.danger
            } else {
                p.text_primary
            })
            .child(right_text);

        root = root.child(h_flex().w_full().flex_1().min_h_0().gap(px(8.)).child(left).child(right));
        root.child(
            h_flex()
                .gap(px(6.))
                .justify_end()
                .child(
                    view::button("bc-copy", "copy", tr("复制结果"), p, true).on_click(cx.listener(
                        |this, _, _, cx| {
                            if !this.backend.convert_output.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    this.backend.convert_output.clone(),
                                ));
                                this.note = tr("已复制").to_string();
                                cx.notify();
                            }
                        },
                    )),
                )
                .children(self.config.allows(Tool::Json).then(||
                    view::button("bc-to-json", "file-code-2", t("devToolboxBackend.sendToJson"), p, false)
                        .on_click(cx.listener(|this, _, w, cx| {
                            let out = this.backend.convert_output.clone();
                            if !out.is_empty() {
                                this.switch(Tool::Json, w, cx);
                                this.submit(Source::Paste(out), w, cx);
                            }
                        }))
                )),
        )
    }
}
